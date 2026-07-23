# Paste pack — open these as separate GitLab issues

Copy each section below into a new issue at  
https://gitlab.com/wiregate1/Wiregate/-/issues/new

Full write-ups with code citations live in this directory (`001`–`006`).

---

## Issue A — HEALTHCHECK false unhealthy (HTTPS on :80)

**Labels:** `bug` `docker` `healthcheck`

`/WireGate/healthcheck --dashboard` reports  
`Port listening but HTTP check failed` when the dashboard serves **HTTPS on port 80**.  
Docker marks the container unhealthy while `/api/health` returns 200/`"status":"healthy"`.

Root cause: `check_dashboard()` in `Src/rust/healthcheck/src/main.rs` probes
`http://:80`, then `https://:443`, then `https://:6060`, but never `https://:80`.
When TLS is on :80 it short-circuits on “port open + HTTP failed”.

Seen on commit `31c0530`, local `Dockerfile.nonroot` build, Ubuntu 22.04 + Docker 29.4.

Details: `Docs/BUG_REPORTS/001-healthcheck-https-on-80.md`

---

## Issue B — `WGD_TOR_PROXY=false` still starts Tor

**Labels:** `bug` `tor` `configuration`

With `WGD_TOR_PROXY=false`, install still runs `make_torrc` / `init_tor_vanguards`
unless `TESTING_MODE=true` (`Src/wiregate.sh` ~1693–1703). Env var is ignored for
startup; only used in a narrower conditional (~1410).

Causes noisy failures when `./configs/tor` bind mount is empty on first boot.

Details: `Docs/BUG_REPORTS/002-tor-ignores-wgd-tor-proxy-false.md`

---

## Issue C — PRAGMA against PostgreSQL in scale mode

**Labels:** `bug` `scale-mode` `database`

`ERROR [wiregate] Failed to execute query: syntax error at or near "PRAGMA"`  
from `DashboardConfig.py` API-key schema probe (`PRAGMA table_info`) under
`DASHBOARD_TYPE=scale`. Fallback to `information_schema` exists but ERROR log remains.

Details: `Docs/BUG_REPORTS/003-pragma-on-postgres-scale-mode.md`

---

## Issue D — Orphaned cleanup: `object list can't be used in 'await' expression`

**Labels:** `bug` `scale-mode` `database`

Startup: `Error during orphaned configuration cleanup: object list can't be used in 'await' expression`.  
Likely `Bootstrap.cleanup_orphaned_configurations` (`delete_keys` missing `await`)
and/or broken `NoOpAsyncManager.async __getattr__` stubs in `Accessors.py`.

Details: `Docs/BUG_REPORTS/004-orphaned-cleanup-await-list.md`

---

## Issue E — Dashboard port docs/compose mismatch (6060 vs HTTPS 80)

**Labels:** `bug` `documentation` `docker`

Stock compose publishes `6060:6060`; runtime listens `https://0.0.0.0:80`; banner
still says `:6060`. Healthcheck comments also assume 6060.

Details: `Docs/BUG_REPORTS/005-dashboard-port-docs-mismatch.md`

---

## Issue F — Non-root bind-mount permission races

**Labels:** `bug` `docker` `nonroot`

UID 1001 cannot write host-owned `./configs/*` → dnscrypt `sed` / torrc publish
permission errors. Needs docs (`chown 1001:1001`) or named volumes.

Details: `Docs/BUG_REPORTS/006-nonroot-bind-mount-permissions.md`
