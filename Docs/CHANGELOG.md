# WireGate Changelog

## 3.0.0 — Rust + Dioxus
- **Full rewrite** — the Python/FastAPI server and Vue/Vite frontend are replaced by one Rust workspace under `Src/rust/`; production images contain no Python or Node runtime
- **Server** — Axum + Tokio with rustls, SQLx, the V2 REST/WebSocket/SSE contract, encrypted sessions, CSRF, API keys, TOTP, LDAP, rate limits, and background workers
- **Web dashboard** — Dioxus 0.7 compiled to WebAssembly, served by the Rust server with an SPA history fallback
- **Desktop app** — native Dioxus client for macOS, Linux, and Windows with profiles, OS keyring, pinned TLS certificates, native dialogs, and notifications
- **Packaging** — `.dmg`/`.app`, `.deb`/`.AppImage`, and `.msi`/setup `.exe` installers; GitHub desktop-installer workflow and a GitLab Linux packaging job
- **Container** — `Dockerfile.nonroot` is now a multi-stage Dioxus + Rust build; scoped sudo helpers and the non-root runtime user are retained
- **Database** — additive SQLite/PostgreSQL bootstrap preserves V2 rows; a golden test upgrades a captured V2 database in place
- **API** — compatibility aliases and response envelopes are preserved for existing scripts and integrations
- **Tests** — Rust unit/golden tests, live-server API/WebSocket suites, benchmarks, and desktop build smoke tests
- **Breaking** — Python entrypoints, Vue sources, `make`, requirements files, and the Nuitka/PyInstaller/PyOxidizer Dockerfiles are removed; users sign in once after upgrading because session internals changed
- **Known limitation** — the legacy Python `vanguards` helper is not shipped; Tor runs without vanguard path selection until a native replacement lands

## orangutan-v2.0.1
- **Performance** — Async `toJson`, `getConfigurations` fast path, Redis/PostgreSQL cache layers, batch `wg show dump`, bulk peer insert, async `SecureCommand`, and `WorkerCoordination` for multi-worker Redis pub/sub
- **Traffic Weir** — Batch `-batch` set/remove APIs via traffic-weir for many peers per interface call
- **Mesh** — Real `apply_mesh` wiring, 20-node stress suite with ICMP traffic verification after churn
- **Tests** — Benchmark harness (`scripts/benchmark/`), mesh stress suite, peer-jobs log-read flake fix at hammer scale
- **API (additive)** — `POST /api/set_peer_rate_limits_batch`, `POST /api/remove_peer_rate_limits_batch`

## orangutan-v2.0.0
- **Production V2 release** — first stable Orangutan line; supersedes all prior beta builds
- **Rust native services** — Replaced Go/C++ helpers with Rust binaries: `healthcheck`, `torflux`, `traffic-weir`, `wg-tcp-tunnel` (`Src/rust/`)
- **Shared Rust library** — `wiregate-common` crate consolidates Tor protocol, flags, and log-format parity tests
- **Non-root container hardening** — Scoped sudo helpers (`Src/sbin/`), digest-pinned base images, hash-pinned `requirements.lock`
- **Python packaging** — Nuitka and PyInstaller Dockerfiles; optional PyOxidizer experimental image
- **Database migrations** — Alembic baseline + shipped `migrations/` for frozen one-file binaries
- **Code structure** — Split monolithic `Core.py` / `core_api.py` into `modules/core/` and `routes/core/` packages
- **Centralised settings** — `Settings.py` dataclass replaces scattered `os.getenv` calls
- **Integration test harness** — Live-stack tests via `docker-compose.test.yml` and `scripts/tests/` (see [TEST_RIG.md](TEST_RIG.md))
- **Frontend** — Vue component splits, Vitest unit tests, pnpm lockfile with Corepack integrity pin
- **Supply-chain** — Documented residual risks and reporting in [SECURITY.md](../SECURITY.md)

## sol-beta-v2.5.2
- DO NOT USE IN PROD IS BETA
- Complete FastAPI Migration - All Flask routes migrated to FastAPI
- Enhanced Security Infrastructure - Comprehensive security middleware stack
- Async Database Architecture - Full async/await support with PostgreSQL + Redis
- Thread Pool & Process Pool Optimization - Parallel processing for bulk operations
- Bug Fixes (Traffic Shaping)
- Sqlite backwards Compatablitly via DASHBOARD_TYPE=scale  # simple (SQLite) or scale (PostgreSQL + Redis)

## sol-beta-v2.3.2
- DO NOT USE IN PROD IS BETA
- Auth Fixed
- K8 tested
- Stripped Img down to required tools and libs only
- 404 on the busybox
- More Bug Fixes
- You need a Redis & Postgress container to run,
- Check docker hub for more info.

## sol-beta-v2.3.1
- DO NOT USE IN PROD IS BETA
- Auth is Broken
- K8 tested
- Stripped Img down to required tools and libs only
- 404 on the busybox
- More Bug Fixes
- You need a Redis & Postgress container to run,
- Check docker hub for more info.

## sol-beta-v2.1.4
- DO NOT USE IN PROD IS BETA
- Auth is Broken
- K8 tested
- More Bug Fixes
- You need a Redis & Postgress container to run,
- Check docker hub for more info.

## sol-beta-v2.1.0
- DO NOT USE IN PROD IS BETA
- More Bug Fixes
- You need a Redis & Postgress container to run.

## sol-beta-v2.0.0
- DO NOT USE IN PROD IS BETA
- Bug Fixes
- You need a Redis & Postgress container to run.

## sol-beta-v0.2.0
- DO NOT USE IN PROD IS BETA
- Swaped to Redis DB Cache Layer
- Auto Migrates sqlite DB from previous versions or WGDashboard.
- Swapped to ASGI with better threading ARCH
- API Rate limits
- Public API reduction. Only Nessary
- Command Execution Hardending via Restricted Shell
- Minor Theme Changes
- Added 404 page.

## casper-beta-v0.1.1
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta-v0.1.0
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta-v0.0.4
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta-v0.0.3
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta-v0.0.2
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta-v0.0.1
- DO NOT USE IN PROD IS BETA
- Probably Broken

## casper-beta
- DO NOT USE IN PROD IS BETA
- Probably Broken

## acid-rain-beta-v0.4.2
- Fixed Tor Save & Reload
- Added Tor Config Stop and Start Button
- Added Tor Log Viewer
- Added Tor Vanguards to Tor DNS
- Streamlined Tor Bootstrap Logging

## acid-rain-beta-v0.4.1
- Fixed Healtcheck

## acid-rain-beta-v0.4
- Bug Fixes
- Awg Kernel Module Support if installed on host
- Rate Limits Fully Fuctional
