# WireGate Bug Reports — Deployment Findings (2026-07-19)

Ready-to-file reports from a fresh **scale-mode** Docker deploy of
[`wiregate1/Wiregate`](https://gitlab.com/wiregate1/Wiregate) built from
source (`Dockerfile.nonroot` → `wiregate:local`).

Upstream issue tracker: <https://gitlab.com/wiregate1/Wiregate/-/issues>  
(Also mirrored historically at <https://gitlab.com/Noxcis/Wiregate>.)

## Environment

| Item | Value |
|------|--------|
| Host | Ubuntu 22.04.5 LTS, kernel `6.8.0-1053-aws`, x86_64 |
| Docker | `29.4.3` / Compose `v5.1.3` |
| Git commit | `31c0530c1cebac57dca47e6fd071ff3d35e956f0` (`main`) |
| Image | Local build `wiregate:local` from `Dockerfile.nonroot` |
| Mode | `DASHBOARD_TYPE=scale` (Postgres 15 + Redis 7) |
| Notable env | `AMNEZIA_WG=true`, `WGD_TOR_PROXY=false`, `WGD_REMOTE_ENDPOINT_PORT=80` |
| Publish | Host `80/tcp` → container `80/tcp` (HTTPS dashboard) |

## Index

| ID | Severity | Title | File |
|----|----------|-------|------|
| WG-BUG-001 | High | Docker HEALTHCHECK marks healthy HTTPS dashboard unhealthy | [001-healthcheck-https-on-80.md](./001-healthcheck-https-on-80.md) |
| WG-BUG-002 | High | `WGD_TOR_PROXY=false` still starts Tor + Vanguards | [002-tor-ignores-wgd-tor-proxy-false.md](./002-tor-ignores-wgd-tor-proxy-false.md) |
| WG-BUG-003 | Medium | Scale mode logs `PRAGMA` SQL error against PostgreSQL | [003-pragma-on-postgres-scale-mode.md](./003-pragma-on-postgres-scale-mode.md) |
| WG-BUG-004 | Medium | Orphaned-config cleanup crashes: `await` on a list | [004-orphaned-cleanup-await-list.md](./004-orphaned-cleanup-await-list.md) |
| WG-BUG-005 | Low | Docs/compose advertise dashboard on `:6060` but runtime listens HTTPS `:80` | [005-dashboard-port-docs-mismatch.md](./005-dashboard-port-docs-mismatch.md) |
| WG-BUG-006 | Low | Bind-mounted `configs/*` permission races for non-root UID 1001 | [006-nonroot-bind-mount-permissions.md](./006-nonroot-bind-mount-permissions.md) |

## How to file

1. Open a new issue on GitLab.
2. Paste the contents of the relevant `00N-*.md` file (everything below the YAML front matter if present).
3. Attach `docker compose logs wiregate` from a repro if available.
4. Label suggestions: `bug`, `docker`, `scale-mode` / `tor` / `healthcheck` as appropriate.

## What still works

Despite the bugs above, the stack was usable:

- Dashboard HTTPS responded `200` on host `:80` (`/api/health` → `"status":"healthy"`).
- Zone interfaces came up: `ADMINS`, `MEMBERS`, `GUESTS`, `LANP2P`.
- Postgres + Redis healthchecks passed.

## Operator notes (not product bugs)

These hurt deploy but are host/operator issues, not WireGate defects:

- Host nginx still bound `:80`/`:443` after another app was stopped.
- Small root volume (~3–6 GiB free) makes multi-stage local builds fragile.
- Some host `curl` OpenSSL builds fail TLS handshake to the dashboard while `openssl s_client` succeeds (client quirk).
