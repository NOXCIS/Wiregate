# Security Implementation Guide

This document describes the controls implemented by the WireGate 3.0 Rust
server. Paths refer to `Src/rust/` unless noted. The container trust model and
supply-chain notes live in [SECURITY.md](../../SECURITY.md).

## Architecture

```text
client ── HTTPS/WSS (rustls)
   │
   ▼
wiregate-server ── rate limit ── security headers ── session ── CSRF ── route
                                                                   │
                                      session cookie or API key ───┤
                                                                   ▼
                                                     wiregate-system CommandRunner
                                                     allow-list, no shell, scoped sudo
```

`build_router` in `wiregate-api/src/lib.rs` applies the layers. Because Axum
executes the last-added layer first, the effective request order is rate limit,
security headers, session decoding, CSRF validation, then the handler.

## Rate limiting and lockout

- `wiregate-api/src/rate_limit.rs` attaches the resolved client address to every
  API request and enforces a sliding window.
- `/api/authenticate` allows 10 requests per 300 seconds per client (the V2
  contract; `AUTH_RATE_LIMIT` raises the floor if configured higher).
- Other API routes allow `API_RATE_LIMIT` requests per `RATE_LIMIT_WINDOW`
  (defaults: 100 per 60 seconds).
- A limited request returns HTTP 429 with `message = "Rate limit exceeded…"` and
  `data` containing `retry_after`, `limit`, `window`, `current_requests`, and
  `identifier`. The native client maps this to `ApiError::RateLimited`.
- Loopback clients and `TESTING_MODE=true` stacks bypass the limiter so local
  development and the API suite are not throttled. The dedicated rate-limit CI
  suite runs with `TESTING_MODE=false` against a non-loopback bridge address.
- Failed logins are additionally tracked by `AuthService` in
  `brute_force_attempts`. After `BRUTE_FORCE_MAX_ATTEMPTS`, the identifier is
  locked for `BRUTE_FORCE_LOCKOUT_TIME` and authentication returns HTTP 423 with
  `remaining_time`. Successful login clears the counter.
- Windows are process-local. A multi-replica deployment enforces limits per
  replica; Redis-shared distributed windows are not implemented in 3.0.

The status, reset, metrics, and distributed-test routes are retained for API
compatibility and read the same limiter state.

## Sessions and CSRF

`wiregate-api/src/session.rs`:

- Session payloads are JSON encrypted with AES-256-GCM. The key is SHA-256 of
  `SESSION_SECRET_KEY` or a generated secret stored at `<db>/.session_secret`
  with mode 0600.
- Cookies are `HttpOnly`, `SameSite=Strict`, and marked `Secure` when the request
  is HTTPS or carries `X-Forwarded-Proto: https`.
- Three cookies are issued: encrypted `session`, `authToken`, and `sessionId`.
  Authenticated requests must present the `authToken` cookie matching the value
  inside the encrypted session; comparisons are constant-time.
- Sessions expire after `SESSION_TIMEOUT` and activity updates the stored
  timestamp.
- CSRF applies to POST/PUT/PATCH/DELETE requests with an authenticated session.
  The client sends `X-CSRF-Token`; mismatch or absence is HTTP 403. Login,
  handshake, and CSRF-validation endpoints are exempt.
- TRACE and CONNECT are rejected. Responses receive `X-Content-Type-Options:
  nosniff`, `X-Frame-Options: DENY`, a strict referrer policy,
  `Cross-Origin-Resource-Policy: same-origin`, and a restrictive
  `Permissions-Policy`.

## Authentication

`wiregate-api/src/auth.rs` and `routes/auth.rs`:

- Local passwords are bcrypt hashes. A legacy plaintext value is accepted once
  and immediately rehashed on successful login.
- New passwords must be at least 8 characters, contain a letter and a number,
  and avoid a common-password list.
- TOTP uses `totp-rs`; the code must be six digits, and enabling TOTP requires a
  verified enrollment step.
- LDAP authentication is attempted when enabled; failures increment the
  brute-force counter and return a generic message.
- API keys are random, shown once, stored as bcrypt hashes, and compared in a
  blocking task to avoid stalling the async runtime. Requests accept the
  `wg-dashboard-apikey` header. Expired keys are filtered on refresh.
- Usernames are sanitized and length-limited before validation.

Authentication failures return the same generic error regardless of whether the
username, password, or TOTP value was wrong.

## Input and path handling

- Configuration names and dynamic table identifiers are validated before use in
  DDL or SQL (`wiregate-store/src/records.rs`). Values are always bound
  parameters.
- `path_join_safe` rejects traversal when serving or writing user-named files.
- Uploaded/imported archives are inspected before extraction; generated `.conf`
  files and private keys are written with restrictive permissions.
- File downloads use explicit content types and never expose paths outside the
  configuration directory.

## Command execution

`wiregate-system/src/command.rs` runs programs with an explicit argument vector,
never through a shell. Callers select from an allow-list of WireGuard/AmneziaWG
and helper programs, and arguments are validated by the calling operation.

Privileged operations use the narrow sudo helpers in `Src/sbin/`; the inventory
and argument constraints are documented in
[SECURITY.md](../../SECURITY.md). The server runs as the unprivileged
`wiregate` user, and the final image contains no interpreter or package manager.

## Secrets and outbound tunnels

- Cloudflare API and tunnel tokens are encrypted at rest with Fernet
  (`wiregate-api/src/fernet.rs`); only masked values are returned through the
  API.
- `cloudflared` receives its token through `TUNNEL_TOKEN`, not argv, and runs
  with `--no-autoupdate`.
- Tunnel output passes through `redact_secrets()` in
  `wiregate-system/src/tunnel.rs`, which masks JWTs and authorization headers.
- Tor control authentication uses a cookie readable only by the `tor` group;
  no control password is placed on a command line.
- Application logs avoid passwords, keys, and session material. Request tracing
  records method/path/status, not bodies.

## TLS

`wiregate-server/src/tls.rs` uses certificates from `SSL_CERTFILE` /
`SSL_KEYFILE`, CLI overrides, or the standard `/WireGate/SSL_CERT` locations. If
none exist, it generates a self-signed pair and logs a warning. `--no-tls` is
development-only and also logs a warning.

## Known gaps

- Rate limits are per process, not Redis-shared across replicas.
- `X-Forwarded-For` is trusted for client identity. Deploy behind a trusted
  reverse proxy that overwrites the header; otherwise clients can rotate it.
- Desktop installers are unsigned until release signing is configured.
- Tor vanguard protection is not bundled in 3.0 (see
  [TOR_SETUP.md](../TOR_SETUP.md)).
