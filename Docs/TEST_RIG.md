# WireGate Test Harness — Documentation

WireGate's test suites run against the **live docker-compose stack**, not a
bespoke spawned container fleet. The production `docker-compose.yml` plus a thin
`docker-compose.test.yml` overlay (which adds the test sidecars) bring up the
real `wiregate` image exactly as it ships; the suites then drive its API,
inspect its container state, and exercise real WireGuard tunnels through a
client sidecar.

---

## Table of Contents

- [Overview](#overview)
- [CI/CD pipeline](#cicd-pipeline)
- [Quick Start](#quick-start)
- [The test overlay](#the-test-overlay)
- [Test scripts reference](#test-scripts-reference)
- [Environment variables](#environment-variables)
- [Tier-3 infrastructure suite](#tier-3-infrastructure-suite)
- [Reports](#reports)
- [Troubleshooting](#troubleshooting)

---

## Overview

```mermaid
flowchart LR
  runner[run_all_tests.sh] -->|compose up -d| stack
  subgraph stack [docker-compose.yml + docker-compose.test.yml]
    wg[wiregate :6060]
    pg[postgres]
    rd[redis]
    mp[wiregate-test-mailpit]
    ld[wiregate-test-ldap]
    cl[wiregate-test-client]
    nb["wiregate-node-b (profile: mesh)"]
  end
  runner -->|wait /api/health, auth via .env| wg
  runner -->|run test_*.sh + rigs| wg
```

Design principles (unchanged from the previous harness, minus the ephemeral
image build):

| Principle | What it means |
|-----------|---------------|
| **Live container** | Suites run against the real compose stack on `:6060`. Credentials come from `.env` (`WGD_USER` / `WGD_PASS`). No ephemeral image build, no bespoke fleet. |
| **No `jq`** | Every request is issued with raw `curl`; responses are inspected via HTTP status + `grep`/`sed` on the raw body (`scripts/test_helpers.sh`). |
| **Full request/response logging** | Every exchange is appended to `test-results/logs/<suite>.log`. |
| **Strict assertions** | Helpers assert exact behavior. Endpoints whose verdict depends on the environment use `assert_well_formed` (200 + valid status). |
| **Self-sufficient suites** | Suites that need a configuration/peer create and clean up their own. |

---

## CI/CD pipeline

GitLab CI (`.gitlab-ci.yml`) runs lint, Docker build, unit tests, and **simple-mode**
API suites on every merge request. Scale mode, benchmarks, and stress/hammer jobs are
manual or scheduled so a push never triggers multi-hour load tests.

See **[CI.md](CI.md)** for stage-to-script mapping, runner requirements (privileged
Docker + DinD), artifact paths, and how to trigger manual hammer/mesh jobs.

---

## Quick Start

```bash
# Run the whole API suite against the live stack. The runner brings the stack
# up (building the image), waits for /api/health, runs every test_*.sh suite,
# aggregates the JSON reports, and LEAVES THE STACK RUNNING.
bash scripts/tests/run_all_tests.sh

# Tear the stack down when you're done:
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v
```

Run a single suite against the already-running stack:

```bash
NO_LIFECYCLE=1 bash scripts/tests/test_peers.sh
```

### Targeted runs (`run_suite.sh`)

Run one suite (or a named group) without the full API matrix. The runner
brings the stack up if needed, authenticates once, runs only what you asked
for, and prints a CI reproduction block:

```bash
bash scripts/tests/run_suite.sh peer_jobs              # one suite
bash scripts/tests/run_suite.sh peers peer_jobs        # several suites
bash scripts/tests/run_suite.sh --group smoke          # integration + auth + welcome + system
bash scripts/tests/run_suite.sh --group api            # full API pass minus async_load/hammer
bash scripts/tests/run_suite.sh --group hammer         # async_load + parallel_hammer
bash scripts/tests/run_suite.sh --group stress         # test_stress + test_mesh_stress
bash scripts/tests/run_suite.sh --group cloudflare     # live Cloudflare ZT tunnel (WG_CF_E2E=1, real creds)
bash scripts/tests/run_suite.sh --list                 # list suites and groups

NO_LIFECYCLE=1 bash scripts/tests/run_suite.sh peer_jobs    # reuse the running stack
WG_RECREATE=1 bash scripts/tests/run_suite.sh rate_limit    # force-recreate wiregate first
WG_DASHBOARD_TYPE=scale bash scripts/tests/run_suite.sh rate_limit   # run against a scale stack
```

Suite names are normalized (`peer_jobs` → `scripts/tests/test_peer_jobs.sh`;
`test_peer_jobs` also accepted); repo-root-relative paths pass through as-is
(e.g. `scripts/integration_test.sh` for the standalone integration smoke).
Results land in `test-results/` (or `test-results/<mode>/` when
`WG_DASHBOARD_TYPE` is set) and the run prints the exact env + command + artifact
paths to reproduce it in CI.

The same subset filter works on the canonical runner:

```bash
WG_SUITES="test_peer_jobs test_rate_limit" WG_DASHBOARD_MODES=simple WG_SKIP_UNIT=1 \
  bash scripts/tests/run_all_tests.sh
```

The auth-bruteforce 429 suite runs on its own special stack and stays on
`bash .gitlab/ci/run-ratelimit.sh`; `scripts/tests/test_pentest.sh` likewise has
its own setup. Both are out of scope for `run_suite.sh`.

Real-tunnel and mesh rigs:

```bash
bash scripts/multi_client_test.sh                 # real WireGuard tunnels via the client sidecar
bash scripts/mesh_server_test.sh                  # mesh API surface (single live node)
COMPOSE_PROFILES=mesh bash scripts/mesh_server_test.sh   # + cross-node end-to-end (node-b)
bash scripts/integration_test.sh                  # frontend + core API + CRUD smoke
```

### Docker-first UI verification

The responsive/console sweep runs against the same `wiregate:prod` image and
Compose stack as the API suites. It signs in through the real `/signin` form, so
the session cookie, TLS, CSP nonce, and Axum static server are all exercised. Do
not use a Python mock or a standalone `dx serve` bundle as acceptance evidence.

```bash
# 1. Build the production image (Dockerfile.nonroot, including the Dioxus WASM stage).
docker compose -f docker-compose.yml -f docker-compose.test.yml build wiregate

# 2. Run the simple/SQLite stack with the TCP dashboard proxy on :6080.
DASHBOARD_TYPE=simple WGD_TOR_PROXY=false \
  docker compose -f docker-compose.yml -f docker-compose.test.yml \
  up -d --no-build wiregate postgres redis dashboard-proxy

# 3. Install the harness's only dependency (playwright-core) and sweep.
cd scripts/ui
npm ci
npm run sweep
```

`scripts/ui/responsive-sweep.mjs` uses the Chrome already installed on the host
(`channel: 'chrome'`); `playwright-core` does not download a browser. It reads
`WGD_USER` / `WGD_PASS` from the environment or the repo `.env`.

Coverage:

- every authenticated shell route, both configuration routes, `/signin`,
  `/share`, `/privacy`, and `/401`, `/403`, `/429`, `/404`;
- 320, 390, 576, 768, 992, and 1440px;
- `document.documentElement.scrollWidth <= innerWidth` and
  `main.scrollWidth <= main.clientWidth` on every page;
- console errors, CSP violations, uncaught page errors, failed requests, and
  `/api/` responses with HTTP 5xx;
- the mobile drawer at every sub-768px breakpoint: it opens, contains the
  sign-out entry, has no horizontal scroll, and closes on navigation;
- at 768px the static 25% sidebar is used and the mobile toggle is gone.

Target a single route or breakpoint while iterating:

```bash
cd scripts/ui
WG_UI_WIDTHS=390 WG_UI_ROUTES=/configuration/GUESTS/peers npm run sweep
```

Results land in `test-results/ui/report.json` (machine-readable) and
`test-results/ui/summary.txt`; screenshots land in
`test-results/ui/screenshots/`. The command exits non-zero on any layout or
runtime failure.

`/share` and `/privacy` are deliberately server-rendered fallbacks from
`wiregate-server/src/site.rs` so they work without the SPA; the sweep verifies
those responses too.

On macOS, the full WireGuard data plane still needs a Linux host or a Docker VM
with `/dev/net/tun` and the matching WireGuard kernel modules available. The UI sweep itself only
needs the dashboard proxy on `:6080`. If the full stack cannot start, fix the
Docker/TUN configuration or run the sweep on a Linux runner — do not silently
fall back to a mock.

---

## The test overlay

`docker-compose.test.yml` is merged on top of the production compose file and
only adds services to the existing `private_network`:

| Service / container | IP | Purpose |
|---------------------|----|---------|
| `wiregate-test-mailpit` | `10.2.0.6` | Real SMTP + HTTP API for the email group |
| `wiregate-test-ldap` | `10.2.0.7` | Seeded OpenLDAP for the LDAP group |
| `wiregate-test-client` | `10.2.0.10` | WireGuard-capable client (`wg`, `iperf3`) for tunnel / rate-limit tests |
| `wiregate-node-b` | `10.2.0.8` | Optional 2nd node for mesh E2E (profile `mesh`, dashboard `:6061`, DB `wiregate_b`) |

The live `wiregate` container resolves the sidecars by hostname over the compose
network, so the suites' default `WG_TEST_MAILPIT` / `WG_TEST_LDAP` names just
work. The `mesh` profile node is opt-in:

```bash
COMPOSE_PROFILES=mesh docker compose -f docker-compose.yml -f docker-compose.test.yml up -d
```

---

## Test scripts reference

| File | Purpose |
|------|---------|
| `scripts/tests/run_all_tests.sh` | Canonical runner: compose up the live stack, wait healthy, run every `test_*.sh`, aggregate reports, leave the stack up. `WG_SUITES` filters the suite list. |
| `scripts/tests/run_suite.sh` | Targeted runner: one suite or named group (`--group smoke/api/hammer/stress/cloudflare`, `--list`) against a live stack, with a CI reproduction block. |
| `scripts/tests/_suite_registry.sh` | Shared data: canonical `ORDERED_SUITES` + `SUITE_GROUPS`, sourced by both runners. |
| `scripts/tests/test_*.sh` | Per-area API suites (auth, configs, peers, cps, backups, infra, mesh, rate_limit, …). |
| `scripts/multi_client_test.sh` | Role-based configs + **real WireGuard tunnels** from the `wiregate-test-client` sidecar to the live server; verifies handshakes. |
| `scripts/mesh_server_test.sh` | Mesh API surface against the live node; cross-node E2E when `COMPOSE_PROFILES=mesh`. |
| `scripts/integration_test.sh` | Frontend SPA + core API + create→peer→delete CRUD smoke. |
| `scripts/test_helpers.sh` | Shared jq-free request/assert library + compose lifecycle + client-sidecar helpers. |
| `scripts/tests/test_rate_limit.sh` | traffic-weir rate-limit API + `tc` qdisc inspection against the live binary (optional iperf3 enforcement). |
| `scripts/tests/test_cloudflare_tunnel.sh` | Live Cloudflare Zero Trust suite (opt-in via `WG_CF_E2E=1`): provisions an isolated scratch config, enables/disables a Cloudflare tunnel via the API, verifies status, loopback binding, idempotent re-enable, and peer-config directives. Self-skips without `WG_CF_E2E=1`. |
| `scripts/tests/test_async_load.sh` | Async concurrency benchmark (`scripts/benchmark_async_concurrency.py`): throughput + latency (p50/p95/p99) at ramping concurrency; informational, not pass/fail. |
| `scripts/ui/responsive-sweep.mjs` | Docker-first responsive, drawer, console, CSP, and error sweep against the live Compose URL (see [Docker-first UI verification](#docker-first-ui-verification)). |
| `scripts/tests/traffic_weir/` | traffic-weir Rust unit and integration tests (independent of the live stack). |
| `docker-compose.test.yml` | Test overlay (sidecars + optional mesh node). |
| `Dockerfile.test-client` | Alpine client image with `wireguard-tools`, `amneziawg`, and `iperf3`. |

---

## Environment variables

### Runner (`run_all_tests.sh`)

| Variable | Default | Description |
|----------|---------|-------------|
| `NO_LIFECYCLE` | `0` | Do not manage the stack; run against `TEST_APP_URL` as-is (both runners). |
| `WG_TEARDOWN` | `0` | Tear the whole stack down on exit instead of leaving it up. |
| `WG_TEST_PORT` | `6060` | Dashboard port. |
| `TEST_USERNAME` / `TEST_PASSWORD` | `WGD_USER` / `WGD_PASS` from `.env` | Dashboard credentials. |
| `TEST_INFRA` | `1` | Run the Tier-3 infra suite against the Mailpit + OpenLDAP sidecars. `SPOOF_INFRA` is honoured as a deprecated alias. |
| `RUN_EMAIL_TESTS`, `RUN_LDAP_TESTS`, `RUN_TOR_TESTS`, `RUN_WEIR_TESTS`, `RUN_NUKE_TESTS`, `RUN_PING_TESTS`, `RUN_POOL_TESTS` | `0` | Opt-in groups in `test_infra.sh` (auto-enabled by `TEST_INFRA` when the matching sidecar/binary is available). |

### Targeted runner (`run_suite.sh`)

| Variable | Default | Description |
|----------|---------|-------------|
| `NO_LIFECYCLE` | `0` | Reuse the running stack instead of ensuring it is up. |
| `WG_RECREATE` | `0` | Force-recreate the `wiregate` container before running. |
| `WG_DASHBOARD_TYPE` | unset | `simple` or `scale`; when set, recreates the stack with that mode and routes results to `test-results/<mode>/`. Also accepted by `run_all_tests.sh` (single-mode override). |
| `WG_SUITES` | unset | (`run_all_tests.sh`) Space-separated subset of the API suites to run, e.g. `test_peer_jobs test_rate_limit`; bare names (`peer_jobs`) also accepted. |
| `WG_DASHBOARD_MODES` | `simple scale` | (`run_all_tests.sh`) Space-separated modes to run; takes priority over `WG_DASHBOARD_TYPE`. |
| `WG_CF_E2E` | `0` | Opt-in live Cloudflare Zero Trust suite (`test_cloudflare_tunnel.sh` / `--group cloudflare`): self-skips unless `1`. Requires real credentials (`CF_API_TOKEN` / `CF_ACCOUNT_ID` / `CF_ZONE_ID` in `.env`) and a live Cloudflare tunnel; never runs in default CI. |

### Mesh / multi-client

| Variable | Default | Description |
|----------|---------|-------------|
| `COMPOSE_PROFILES=mesh` | unset | Enable the optional second node for cross-node mesh E2E. |
| `WG_NODE_B_URL` | `https://localhost:6061` | Second node's dashboard. |
| `RUN_WEIR_BANDWIDTH` | `0` | Attempt the iperf3 enforcement measurement in `test_rate_limit.sh`. |

---

## Tier-3 infrastructure suite

With `TEST_INFRA=1` (the runner default) the compose overlay provides two real
backing services so `scripts/tests/test_infra.sh` runs for real instead of
skipping:

- **Mailpit** (`wiregate-test-mailpit`) — a real SMTP server with an HTTP API,
  started with `MP_SMTP_AUTH_ACCEPT_ANY=1` / `MP_SMTP_AUTH_ALLOW_INSECURE=1` so
  WireGate's mandatory `smtplib.login()` succeeds over a plain connection.
  `/api/email/send` completes a real SMTP transaction; the suite then queries
  Mailpit's `/api/v1/messages` to confirm delivery.
- **OpenLDAP** (`wiregate-test-ldap`) — seeded from
  `scripts/tests/fixtures/ldap/bootstrap.ldif` (base `dc=wiregate,dc=local`,
  admin `cn=admin,dc=wiregate,dc=local` / `adminpass`, `ou=users`, test account
  `uid=wiregateuser` / `testpass`). The LDAP group exercises
  `/api/testLDAPConnection`, the settings round-trip (asserting no
  `bind_password` leak) and a real LDAP login through `/api/authenticate` in an
  isolated session.

Both sidecars carry compose healthchecks, so the runner only proceeds once they
are ready.

---

## Reports

- Per-suite JSON: `test-results/api-tests-<suite>.json`
- Per-suite request/response logs: `test-results/logs/<suite>.log`
- The runner aggregates pass/fail/skip counts directly from the JSON reports.

---

## Troubleshooting

### Stack never becomes healthy

```bash
docker compose -f docker-compose.yml -f docker-compose.test.yml logs --tail 50 wiregate
```

Common causes: Postgres/Redis not yet healthy (the runner waits up to 180s),
port `6060` already in use, or a bad value in `.env`.

### Host port unreachable after recreate

After `docker compose up --force-recreate`, the host neighbour table can keep
an `INCOMPLETE` entry for the static compose IP (`10.2.0.3`) while the veth
MAC changed.  Symptom: `curl https://127.0.0.1:6060/api/health` times out,
but the container healthcheck passes and in-network probes succeed.

Clear the stale entry (replace `br-…` with your compose bridge from
`ip neigh show 10.2.0.3`):

```bash
sudo ip neigh del 10.2.0.3 dev br-XXXXXXXXXXXX
curl -sk https://127.0.0.1:6060/api/health
```

This is a host/kernel ARP cache issue, not a WireGate application failure.

### WireGuard handshake fails (multi_client / rate_limit)

```bash
docker exec wiregate wg show                 # server-side state
docker exec wiregate-test-client wg show wg0 # client-side state
```

The client reaches the server as `wiregate:<listen-port>` over the compose
network; the config's listen port must be inside the published `4430-4433/udp`
range.

### Rate-limit tests skip

The rate-limit suite needs the `traffic-weir` binary in the live container
(`/WireGate/traffic-weir`) and a kernel that supports the chosen `tc` scheduler.
When either is absent the affected assertions `SKIP` with a reason rather than
failing.
