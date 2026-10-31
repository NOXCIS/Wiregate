# WireGate Architecture

WireGate 3.0 is one Rust workspace that produces the server, the browser client,
the desktop client, and native helpers. There is no Python or Node runtime in the
production image.

## Runtime overview

```text
Browser (Dioxus/WASM)        Desktop (Dioxus/WebView)
          \                         /
           HTTPS + WSS (cookie, CSRF, API key)
                          |
                    wiregate-server
             axum router / TLS / SPA host
                          |
              +-----------+------------+
              |                        |
        wiregate-api             background workers
     auth, REST, SSE, WS       stats, jobs, config watch,
              |                 metrics, tunnel supervisor
              |
       +------+--------+-----------------+
       |               |                 |
  wiregate-store  wiregate-domain  wiregate-system
  SQLite/Postgres  config + model   allow-listed commands,
  Redis cache      IP/key/CPS      wg/awg, hooks, archives,
                                   traffic stats, tunnels
              |
        dashboard.conf, WireGuard/AmneziaWG configs,
        SQLite/PostgreSQL, Redis, host binaries
```

The server defaults to SQLite in simple mode. Scale mode uses PostgreSQL and can
use Redis for shared cache state. Both modes keep the V2 table layout so an
existing database can be opened in place; bootstrap only adds missing tables and
columns.

## Workspace layout

| Crate | Responsibility |
|-------|----------------|
| `wiregate-types` | API envelopes, shared DTOs, error representation |
| `wiregate-common` | Small cross-crate utilities |
| `wiregate-domain` | Config/peer model, validation, key and IP allocation, CPS, lossless `.conf` parser/writer |
| `wiregate-store` | SQLx repositories, schema bootstrap, Redis/memory cache, peer tables |
| `wiregate-system` | Allow-listed command runner, WireGuard/AmneziaWG lifecycle, hooks, archives, stats, telemetry, traffic weir, tunnel supervisors |
| `wiregate-api` | Axum router, settings, auth, sessions, CSRF, API keys, LDAP, TOTP, REST/SSE/WebSocket handlers |
| `wiregate-server` | Entrypoint, TLS discovery/generation, SPA/static hosting, background workers, graceful shutdown |
| `wiregate-client` | Native HTTPS/WebSocket client with TLS pinning and cookie jar |
| `wiregate-cli` | Operator CLI |
| `wiregate-ui` | Shared Dioxus components and screens for web and desktop |
| `wiregate-web` | WASM entrypoint and browser platform services |
| `wiregate-desktop` | Native entrypoint, profiles, keyring, desktop platform services |
| `healthcheck`, `torflux`, `traffic-weir`, `wg-tcp-tunnel` | Native helper binaries |

## Server startup

1. `Settings::load` reads environment configuration (`WGD_*`, database URL,
   Redis, prefixes, timeouts, and paths).
2. `AppState::new` opens the store, loads `dashboard.conf`, initializes auth and
   the session cipher, builds the WireGuard backend and hook store, then reloads
   configurations from disk.
3. `build_router` mounts public and protected API routes under `/api`, applies
   CSRF, session, and security-header middleware, and wraps everything with the
   state.
4. `site::build_router` serves the Dioxus SPA and static assets, including the
   history fallback for client-side routes.
5. TLS certificates are taken from CLI/environment overrides, discovered under
   the configured certificate paths, or generated as a self-signed pair. The
   listener is `axum-server` with rustls.
6. Background tasks start with a shared cancellation token. On `SIGINT` or
   `SIGTERM`, the listener stops accepting connections, workers are cancelled,
   and tunnel supervisors are stopped with a bounded timeout.

`--no-tls` exists for local development and logs a warning. Production defaults
to HTTPS, matching the previous server.

## API and request lifecycle

The public surface mirrors the V2 API: REST endpoints use the
`{status, message, data, error}` envelope, and compatibility aliases and trailing
slashes are preserved where clients relied on them. HTTP routes cover
configurations, peers, dashboard settings, API keys, jobs, share links,
snapshots, tunnels, Cloudflare, Tor, mesh, traffic weir, CPS, metrics, database,
utilities, email, locale, health, and pools.

Authentication paths:

- **Browser session** — encrypted `session` cookie plus an `authToken` CSRF
  cookie/value. Session secrets are loaded from the environment or generated and
  stored with restrictive permissions.
- **API key** — `X-API-Key` (and the legacy accepted header) for scripted access
  to protected endpoints and WebSocket routes.
- **TOTP and LDAP** — optional second factor and directory authentication.
- **Rate limits** — authentication and sensitive endpoints are bounded, with
  lockout behavior recorded in the store.

Middleware runs rate limiting first, then security headers, session decoding, and
CSRF validation for state-changing methods. Login attempts additionally use a
persisted brute-force lockout. WebSocket upgrades validate origin, then
accept either an API key or a session cookie. The `/ws/dashboard` channels cover
configurations, system status, peer list, and traffic data;
`/ws/live_stats` and `/ws/system_status` are compatibility aliases. SSE streams
serve configuration status and metrics.

All responses pass through a body-size limit and request tracing. Errors are
mapped to the same envelope so the Dioxus UI and existing API clients can handle
them uniformly.

## Configuration and domain model

Each WireGuard/AmneziaWG configuration is a `.conf` file under the configured
`wg_conf_path`. `wiregate-domain` parses and writes those files without dropping
unknown keys or comments it does not own, and provides:

- interface/peer model with optional AmneziaWG fields (CPS, junk packets, etc.)
- key generation and validation
- peer IP allocation, pool selection, and range checks
- configuration validation used by both REST handlers and the UI
- name/identifier rules for files and dynamic tables

The registry reloads configuration files periodically and on demand. A config
watcher detects external edits, so changes made by `wg-quick` or an administrator
appear without restarting the server.

## Persistence

`wiregate-store` uses SQLx's `Any` driver so SQLite and PostgreSQL share the same
repository code. It handles backend-specific quoting and type differences
internally.

Fixed tables cover jobs, job logs, API keys, settings, sessions, share links,
snapshots, and other dashboard state. Per-configuration tables are created
dynamically: `<name>`, `<name>_restrict_access`, `<name>_deleted`,
`<name>_transfer`, and `<name>_cps_metrics`. Identifiers are validated before
being interpolated into DDL or SQL.

Schema bootstrap is additive and idempotent. It creates missing fixed tables and
adds missing columns without dropping or rewriting existing rows, which is what
allows a V2 SQLite database to be upgraded in place. The golden upgrade test in
`wiregate-store/src/db.rs` loads the captured V2 fixture, inserts legacy rows,
then opens it through the current store.

Redis is optional. When configured, it backs shared cache entries; when absent,
an in-process cache is used, which is sufficient for a single simple-mode
instance.

## Host operations

`wiregate-system` never shells out through an unrestricted string. Every external
command goes through `CommandRunner`, which takes a program and argument vector
from an allow-list and runs without a shell. WireGuard/AmneziaWG operations are
modeled on top of that runner, including interface up/down, peer apply, live
stats, and configuration dumps.

The production container starts as root only long enough to fix ownership and
prepare the network namespace, then drops to the unprivileged `wiregate` user.
Narrowly scoped sudo helpers under `Src/sbin` cover the remaining privileged
operations that require it. Archives and restores are validated before writing;
generated configuration files and private keys are written with restrictive
permissions.

Tunnel supervisors own child processes for WireGuard TCP tunnels, Cloudflare
tunnels, and Tor. They track desired state, restart on exit, and are stopped
during shutdown. Traffic weir integrates with `traffic-weir` for shaping, and
`torflux` handles Tor circuit rotation. The legacy Python `vanguards` guard
selection process is not shipped in the 3.0 image; see [TOR_SETUP.md](TOR_SETUP.md).

## Web and desktop clients

`wiregate-ui` contains all screens and widgets. It is compiled twice:

- `wiregate-web` targets `wasm32-unknown-unknown`; `dx build` emits the bundle
  served by the Rust server.
- `wiregate-desktop` targets the host platform and renders the same UI in the
  native WebView through Dioxus desktop.

Platform-specific behavior (keyring, native file dialogs, notifications,
clipboard, TLS trust prompts) lives behind small service abstractions. The
desktop client stores profiles locally, pins server certificates, and connects
through `wiregate-client`. The browser build uses the same HTTP contract and the
server's cookies.

## Deployment topology

Simple mode runs one container with SQLite. Scale mode runs the same image with
PostgreSQL and optionally Redis, plus a shared `wg_conf_path` volume. The image
contains only the server, native helpers, the built SPA, locales, and license
files. Network capabilities and the host's `/dev/net/tun` are the only runtime
privileges required; all application processes run as the non-root user.

Compose, Kubernetes, and systemd assets are documented in
[INSTALLATION.md](INSTALLATION.md). Desktop packaging is documented in
[DESKTOP.md](DESKTOP.md).

## Testing

- Rust unit and golden tests live next to each crate. Fixtures captured from V2
  (configs, database dumps, API envelopes, crypto vectors, backups) live under
  `Src/rust/test-corpora`.
- API and integration suites drive the Rust server through HTTP and WebSocket.
- `scripts/tests/run_all_tests.sh` is the entrypoint used locally and by CI; it
  selects the Rust engine, starts required services, and reports results in the
  same format as the previous suite.
- Desktop bundles are smoke-tested in packaging CI by building each native
  format; release artifacts are checksummed before publication.
