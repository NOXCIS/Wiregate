# WireGate Mesh Test Rig — Documentation

Comprehensive Docker-based integration test harness for WireGate multi-server
mesh deployments.  Spins up N WireGate servers on a shared backbone, each
hosting M WireGuard configurations with P client peers, then runs end-to-end
API + WireGuard tunnel connectivity tests across the mesh.

---

## Table of Contents

- [API Test Suite (hermetic)](#api-test-suite-hermetic)
- [Architecture](#architecture)
- [Topology](#topology)
- [Quick Start](#quick-start)
- [Test Scripts Reference](#test-scripts-reference)
- [Environment Variables](#environment-variables)
- [Test Phases](#test-phases)
- [Platform Support](#platform-support)
- [Reports](#reports)
- [Troubleshooting](#troubleshooting)
- [Custom Scenarios](#custom-scenarios)

---

## API Test Suite (hermetic)

The endpoint test suites under `scripts/tests/test_*.sh` are driven by a single
canonical, **hermetic** runner that owns the WireGate container lifecycle:

```bash
# Build the test image once (deps venv + bind-mounted source):
docker build -t wiregate-test-deps:latest .

# Run the whole API suite. The runner boots a fresh WireGate (+Redis),
# waits for /api/health, runs every suite, aggregates the JSON reports,
# then tears the container down.
bash scripts/tests/run_all_tests.sh
```

### Design principles

These suites were rebuilt to remove long-standing flaws in the old harness:

| Principle | What it means |
|-----------|---------------|
| **Hermetic environment** | The runner starts a fresh ephemeral WireGate container per run (never "whatever is on localhost"). Each run is reproducible from a known-good boot. |
| **No `jq`** | Every request is issued with raw `curl`. Responses are inspected via HTTP status codes + `grep`/`sed` on the raw body (see helpers in `scripts/test_helpers.sh`). No JSON-parser dependency on the host. |
| **Full request/response logging** | Every exchange (method, URL, request headers/body, response status/headers/body) is appended to `test-results/logs/<suite>.log` — failures are diagnosed from a durable artifact, not guesswork. |
| **Strict assertions** | Helpers assert exact expected behavior. The old "status=true OR status=false both pass" habit is gone. Endpoints whose verdict legitimately depends on the environment (optional binary absent, feature disabled) use `assert_well_formed` (200 + valid status), which documents that the verdict is intentionally not asserted. |
| **Self-sufficient suites** | Suites that need a configuration/peer create their own and clean up, so they run meaningfully against an empty hermetic instance. |

### Runner environment variables

| Variable | Default | Description |
|----------|---------|-------------|
| `KEEP_CONTAINERS` | `0` | Leave the WireGate container running after the run |
| `NO_LIFECYCLE` | `0` | Do not manage the container; run against `TEST_APP_URL` as-is (iterate against an already-running instance) |
| `WG_TEST_PORT` | `16060` | Host/container port for the ephemeral instance |
| `WG_TEST_IMAGE` | `wiregate-test-deps:latest` | WireGate test image |
| `TEST_USERNAME` / `TEST_PASSWORD` | `admin` / `admin` | Dashboard credentials |
| `TEST_INFRA` | `1` | Start the real infrastructure sidecars (Mailpit + OpenLDAP) and run the Tier-3 infra suite against them (see below). Set `0` to skip the sidecars and leave those groups skipped. `SPOOF_INFRA` is honoured as a deprecated alias. |
| `RUN_EMAIL_TESTS`, `RUN_LDAP_TESTS`, `RUN_TOR_TESTS`, `RUN_WEIR_TESTS`, `RUN_NUKE_TESTS`, `RUN_PING_TESTS`, `RUN_POOL_TESTS` | `0` | Opt-in groups in `test_infra.sh` (auto-enabled by `TEST_INFRA` when the matching sidecar/binary is available) |

### traffic-weir (rate limiting)

The peer rate-limit tests need the `traffic-weir` binary inside the container.
The harness builds it once from `Src/rust` using a `rust:1.90-alpine` builder
(matching the production binary — a static musl build), caches it at
`.test-data/bin/traffic-weir`, and bind-mounts it to `/WireGate/traffic-weir`.
No host Rust toolchain is required. If the build is unavailable, the rate-limit
tests skip rather than fail.

### Test infrastructure sidecars (`TEST_INFRA=1`)

The Tier-3 `test_infra.sh` suite covers endpoints that normally need external
services. With `TEST_INFRA=1` (the runner default) the runner starts two real
backing services on the test network — after WireGate is healthy — so these
groups run for real instead of being skipped:

- **Mailpit** (`axllent/mailpit:latest`, container `wiregate-test-mailpit`) — a
  real SMTP server with an HTTP API. Started with `MP_SMTP_AUTH_ACCEPT_ANY=1`
  and `MP_SMTP_AUTH_ALLOW_INSECURE=1` so WireGate's mandatory `smtplib.login()`
  succeeds over a plain (`encryption:NONE`) connection. WireGate's `Email/*`
  settings are pointed at it; `/api/email/send` (plain + peer attachment)
  completes a real SMTP transaction and the suite then queries Mailpit's
  `/api/v1/messages` to confirm the message actually arrived.
- **OpenLDAP** (`osixia/openldap:1.5.0`, container `wiregate-test-ldap`) — seeded
  from `scripts/tests/fixtures/ldap/bootstrap.ldif` with base `dc=wiregate,dc=local`,
  admin `cn=admin,dc=wiregate,dc=local` / `adminpass`, an `ou=users` OU, and one
  test account `uid=wiregateuser` / `testpass`. The LDAP group exercises
  `/api/testLDAPConnection`, the `saveLDAPSettings`/`getLDAPSettings` round-trip
  (asserting no `bind_password` leak), and a real LDAP login through
  `/api/authenticate`. The login runs in an isolated throwaway session, and LDAP
  is re-disabled immediately afterwards (enabling LDAP routes all new logins
  through OpenLDAP), so the shared admin session is never disturbed.
- **Pool / Ping** — enabled (pool needs no backing service; ping targets
  loopback `127.0.0.1`, no egress).
- **Tor** — enabled; the config/process/logs endpoints respond correctly
  without a live daemon, so they are asserted well-formed (not "running").
- **Nuke** — auto-enabled when the `traffic-weir` binary is mounted in the
  container; targets the suite's throwaway config, not production data.

Both sidecars use a readiness probe (Mailpit's HTTP API; an authenticated
`ldapsearch` for the seeded user) with a ~30s timeout, and are torn down
automatically with the WireGate container. The throwaway config the suite
creates is also removed on exit.

### Running a single suite

Each suite can run standalone against an already-running instance:

```bash
# Against the hermetic container the runner left up (KEEP_CONTAINERS=1):
NO_LIFECYCLE=1 TEST_APP_URL=https://127.0.0.1:16060 \
  WIREGATE_CONTAINER=wiregate-apitest \
  bash scripts/tests/test_peers.sh
```

### Reports

- Per-suite JSON: `test-results/api-tests-<suite>.json`
- Per-suite request/response logs: `test-results/logs/<suite>.log`
- The runner aggregates pass/fail/skip counts directly from the JSON reports.

---

## Architecture

### Components

```
┌──────────────────────────────────────────────────────────────┐
│                      Test Orchestrator                       │
│                 scripts/mesh_test_rig.sh                     │
├──────────────────────────────────────────────────────────────┤
│  ┌─────────────┐  ┌─────────────┐  ┌──────────────────────┐ │
│  │ docker run   │  │ docker exec │  │ curl → WireGate API  │ │
│  │ (servers)    │  │ (wg-quick)  │  │ (CRUD + mesh ops)   │ │
│  └──────┬──────┘  └──────┬──────┘  └──────────┬───────────┘ │
├─────────┼────────────────┼────────────────────┼─────────────┤
│         ▼                ▼                    ▼             │
│  ┌───────────────────────────────────────────────────────┐  │
│  │              Docker Engine (daemon)                    │  │
│  │  ┌─────────┐  ┌─────────┐  ┌─────────┐  ┌─────────┐  │  │
│  │  │Server A │  │Server B │  │Server C │  │  Redis  │  │  │
│  │  │(Python) │  │(Python) │  │(Python) │  │ (alpine)│  │  │
│  │  └────┬────┘  └────┬────┘  └────┬────┘  └────┬────┘  │  │
│  │       │            │            │            │        │  │
│  │  ─────┼────────────┼────────────┼────────────┼─────   │  │
│  │       │   mesh-backbone network (10.200.0.0/16)  │     │  │
│  │  ─────┼────────────┼────────────┼─────────────────    │  │
│  │       │            │            │                     │  │
│  │  ┌────┴────┐  ┌────┴────┐  ┌────┴────┐               │  │
│  │  │Clients │  │Clients │  │Clients │               │  │
│  │  │(Alpine)│  │(Alpine)│  │(Alpine)│               │  │
│  │  └────────┘  └────────┘  └────────┘               │  │
│  │  site-a-net   site-b-net   site-c-net               │  │
│  └───────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────┘
```

### Key Design Decisions

1. **Dynamic container orchestration.**  Server and client containers are
   created/destroyed by the test script using raw `docker run` commands rather
   than `docker compose`.  This allows arbitrary scaling (1–5 servers, any
   number of configs/peers) without needing to generate compose files on the
   fly.

2. **Shared Redis.**  All WireGate servers connect to a single Redis instance
   on the mesh backbone.  This provides session sharing and distributed
   coordination — a realistic production pattern.

3. **Per-server site networks.**  Each server has its own isolated Docker
   bridge network for client containers.  This simulates real multi-site
   deployments where client LANs are separate.

4. **WireGuard userspace fallback.**  On macOS / Apple Silicon, the WireGuard
   kernel module is not available.  The test clients use `wireguard-tools`
   (userspace `wg(8)`) which supports handshake negotiation even without
   kernel support.  ICMP ping across Docker bridges is unreliable on macOS
   Docker Desktop; tests that require raw IP connectivity are skipped
   gracefully.

---

## Topology

### Networks

| Network            | Subnet            | Purpose                        |
|--------------------|-------------------|--------------------------------|
| `wg-mesh-backbone` | `10.200.0.0/16`   | Inter-server mesh + Redis      |
| `wg-site-a`        | auto (bridge)     | Clients for Server A           |
| `wg-site-b`        | auto (bridge)     | Clients for Server B           |
| `wg-site-c`        | auto (bridge)     | Clients for Server C           |
| `wg-site-d`        | auto (bridge)     | Clients for Server D (if ≥4)   |
| `wg-site-e`        | auto (bridge)     | Clients for Server E (if =5)   |

### Default 3-Server Deployment

```
  mesh-backbone (10.200.0.0/16)
 ┌───────────────────────────────────────────────────────┐
 │                                                       │
 │  Server A (10.200.0.x)   Server B (10.200.0.y)        │
 │  ┌─────────────────┐     ┌─────────────────┐          │
 │  │ cfg-a-1         │     │ cfg-b-1         │          │
 │  │ 10.99.1.1/24    │     │ 10.99.3.1/24    │          │
 │  │  :51821         │     │  :51831         │          │
 │  │                 │     │                 │          │
 │  │ cfg-a-2         │     │ cfg-b-2         │          │
 │  │ 10.99.2.1/24    │     │ 10.99.4.1/24    │          │
 │  │  :51822         │     │  :51832         │          │
 │  │                 │     │                 │          │
 │  │ mesh-hub-a      │◄───►│ mesh-hub-b      │          │
 │  │ 10.200.1.1/24   │     │ 10.200.2.1/24   │          │
 │  │  :51825         │     │  :51835         │          │
 │  └────────┬────────┘     └────────┬────────┘          │
 │           │                       │                   │
 │  ┌────────┴────────┐     ┌────────┴────────┐          │
 │  │ Server C        │     │    Redis        │          │
 │  │ cfg-c-1, cfg-c-2│     │ (10.200.0.x)    │          │
 │  │ mesh-hub-c      │     │                 │          │
 │  └────────┬────────┘     └─────────────────┘          │
 └───────────┼───────────────────────────────────────────┘
             │
   ┌─────────┴──────────┐
   │   wg-site-c        │
   │  client-c-cfg1-p1  │
   │  client-c-cfg1-p2  │
   │  client-c-cfg2-p1  │
   │  client-c-cfg2-p2  │
   └────────────────────┘
```

### WireGuard IP Assignment

Per server (index `i` where a=0, b=1, c=2, ...):

| Config       | Subnet                    | Server Addr        | Peer IPs                   |
|-------------|---------------------------|--------------------|----------------------------|
| cfg-{l}-1   | 10.99.`{i*2+1}`.0/24     | 10.99.`{i*2+1}`.1  | 10.99.`{i*2+1}`.101–1xx   |
| cfg-{l}-2   | 10.99.`{i*2+2}`.0/24     | 10.99.`{i*2+2}`.1  | 10.99.`{i*2+2}`.101–1xx   |
| ...         | ...                       | ...                | ...                        |
| mesh-hub-{l}| 10.200.`{i+1}`.0/24      | 10.200.`{i+1}`.1   | — (server-to-server only)  |

---

## Quick Start

### Prerequisites

- **Docker** with BuildKit enabled
- **jq** (`brew install jq` on macOS, `apt install jq` on Linux)
- **wireguard-tools** (optional; keygen falls back to Python)

### Build the Images

```bash
# From the repo root:

# Build the WireGate test server image (one-time)
docker build -t wiregate-test-deps:latest .

# The test-client image is built automatically on first run
# (use NO_BUILD=1 to skip if already built)
```

### Run the Default Test

```bash
# Default: 3 servers, 2 configs each, 2 peers per config
bash scripts/mesh_test_rig.sh
```

### Scale It Up

```bash
# 5 servers, 4 configs each, 6 peers each, run 3 stress cycles
SERVERS=5 CONFIGS_PER_SERVER=4 PEERS_PER_CONFIG=6 REPEAT=3 \
  bash scripts/mesh_test_rig.sh
```

### API-Only Mode

```bash
# Skip WireGuard tunnel setup (only API endpoint tests)
API_ONLY=1 bash scripts/mesh_test_rig.sh
```

### Debug Mode

```bash
# Leave all containers running after the test
KEEP_CONTAINERS=1 bash scripts/mesh_test_rig.sh

# Then inspect:
docker exec -it wg-server-a bash
docker logs wg-server-a
docker exec -it client-a-cfg1-p1 wg show wg0
```

---

## Test Scripts Reference

### `scripts/mesh_test_rig.sh` — The Main Test Rig

The primary multi-server mesh test orchestrator.  Handles:

- Dynamic server scaling (1–5 servers)
- Multi-config per server (1–10+ configs)
- Multi-peer per config (1–10+ peers)
- Repeat stress cycles
- Full API endpoint coverage
- Markdown + JSON reports

```bash
# Environment control
SERVERS=3 CONFIGS_PER_SERVER=2 PEERS_PER_CONFIG=2 REPEAT=1 \
  bash scripts/mesh_test_rig.sh
```

### `scripts/multi_client_test.sh` — Single-Server Multi-Client

Tests one WireGate server with multiple role-based WireGuard configs
(Admins, Members, Guests).  Good for quick smoke tests.

```bash
bash scripts/multi_client_test.sh              # full suite
bash scripts/multi_client_test.sh --api-only   # API only
bash scripts/multi_client_test.sh --keep       # keep containers
```

### `scripts/mesh_server_test.sh` — Original 3-Server Mesh

The predecessor to `mesh_test_rig.sh`.  Fixed topology with 3 servers,
2 configs each.  Kept for backward compatibility.

```bash
bash scripts/mesh_server_test.sh
CLIENTS_PER_SERVER=3 bash scripts/mesh_server_test.sh
```

### `docker-compose.test.yml` — Shared Infrastructure

Defines the shared networks and Redis service.  Can be used standalone
to bootstrap the environment:

```bash
# Start shared services
docker compose -f docker-compose.test.yml up -d redis

# Run the test rig (it auto-creates server/client containers)
bash scripts/mesh_test_rig.sh

# Tear down
docker compose -f docker-compose.test.yml down
```

---

## Environment Variables

### Test Rig Configuration

| Variable             | Default                      | Description                                |
|----------------------|------------------------------|--------------------------------------------|
| `SERVERS`            | `3`                          | Number of WireGate servers (1–5)           |
| `CONFIGS_PER_SERVER` | `2`                          | WireGuard configs per server               |
| `PEERS_PER_CONFIG`   | `2`                          | Client peers per config                    |
| `REPEAT`             | `1`                          | Stress cycle repetitions (create/delete)   |
| `API_ONLY`           | `0`                          | Skip WireGuard tunnel setup (=1)           |
| `NO_BUILD`           | `0`                          | Skip client image build (=1)               |
| `KEEP_CONTAINERS`    | `0`                          | Keep containers after run (=1)             |
| `TEST_SERVER_IMAGE`  | `wiregate-test-deps:latest`  | WireGate server Docker image               |
| `TEST_USERNAME`      | `admin`                      | Dashboard username                         |
| `TEST_PASSWORD`      | `admin`                      | Dashboard password                         |

### Port Allocation (computed from server index)

| Server   | Dashboard | WG Base | Mesh Hub |
|----------|-----------|---------|----------|
| Server A | 18070     | 51820   | 51825    |
| Server B | 18071     | 51830   | 51835    |
| Server C | 18072     | 51840   | 51845    |
| Server D | 18073     | 51850   | 51855    |
| Server E | 18074     | 51860   | 51865    |

---

## Test Phases

The `mesh_test_rig.sh` executes in 17 sequential phases:

| Phase | Name                           | Description                                        |
|-------|--------------------------------|----------------------------------------------------|
| 1     | Build images                   | Builds `wiregate-test-client` Docker image         |
| 2     | Create networks                | Mesh backbone + per-server site networks           |
| 3     | Start Redis                    | Shared Redis on mesh backbone                      |
| 4     | Start WireGate servers         | N server containers with NET_ADMIN cap             |
| 5     | Wait for healthy               | Poll `/api/health` until all servers ready         |
| 6     | Authenticate                   | Login on each server via `/api/authenticate`       |
| 7     | Resolve mesh IPs               | Get Docker-assigned IPs on mesh backbone           |
| 8     | Create WireGuard configs       | M configs per server + mesh-hub per server          |
| 9     | Mesh cross-connect             | Add peer entries to mesh-hub on each server        |
| 10    | Start client containers        | N × M × P Alpine containers with WireGuard          |
| 11    | Register client peers          | API peer registration on each config               |
| 12    | Configure WireGuard tunnels    | wg-quick up on each client, verify handshake       |
| 13    | Connectivity tests             | wg show, ICMP ping (best-effort), cross-site       |
| 14    | API endpoint coverage          | 15+ endpoints per server (health, configs, mesh…)  |
| 15    | Stress / repeat cycles         | REPEAT cycles of create N configs → verify → delete |
| 16    | Cleanup test configs           | Delete all configs from all servers                |
| 17    | Tear down + report             | wg-quick down, generate JSON + Markdown reports    |

### Phase 15: Stress / Repeat Cycles

When `REPEAT > 1`, the stress phase runs R cycles.  Each cycle:

1. Creates `CONFIGS_PER_SERVER` temporary WireGuard configs on Server A
2. Registers `PEERS_PER_CONFIG` peer entries per config
3. Verifies all configs via API
4. Deletes all temporary configs

This validates the config/peer CRUD pipeline at scale without needing actual
WireGuard tunnel setup for each cycle.

---

## Platform Support

### Linux (Recommended)

| Feature                           | Status |
|-----------------------------------|--------|
| WireGuard kernel module           | ✓      |
| WireGuard handshakes              | ✓      |
| ICMP ping (intra-site)            | ✓      |
| ICMP ping (cross-site via mesh)   | ✓      |
| Internet routing through tunnel   | ✓      |
| Full API test coverage            | ✓      |

### macOS / Apple Silicon (M-series)

| Feature                           | Status | Notes                                       |
|-----------------------------------|--------|---------------------------------------------|
| WireGuard kernel module           | ✗      | Not available in Docker Desktop             |
| WireGuard handshakes              | ✓      | Userspace `wg(8)` via wireguard-tools       |
| ICMP ping (intra-site)            | ~      | Docker bridge may not forward ICMP          |
| ICMP ping (cross-site via mesh)   | ~      | Skipped gracefully                           |
| Internet routing through tunnel   | ~      | May need host NAT / ip_forward              |
| Full API test coverage            | ✓      |                                              |

Tests that cannot run on macOS are marked `SKIP` with a descriptive reason
rather than `FAIL`, so the test suite still passes.

---

## Reports

### Terminal Output

Colour-coded output during the run:

- `✓` Green — test passed
- `✗` Red — test failed
- `⊘` Yellow — test skipped (with reason)

### JSON Report

Written to `test-results/mesh-rig-{timestamp}.json`:

```json
{
  "timestamp": "2026-06-08T12:00:00Z",
  "suite": "mesh-rig",
  "total_tests": 156,
  "passed": 142,
  "failed": 0,
  "skipped": 14,
  "duration_seconds": 180,
  "tests": [...]
}
```

### Markdown Report

Written to `test-results/mesh-rig-{timestamp}.md`.  Includes:

- Run metadata (platform, duration, configuration)
- Summary table
- Topology diagram (text)
- Per-test results table
- Platform-specific notes
- Environment info (Docker, WireGuard, jq versions)

---

## Troubleshooting

### WireGuard handshake fails

```bash
# Check server-side WireGuard state
docker exec wg-server-a wg show

# Check client-side
docker exec client-a-cfg1-p1 wg show wg0

# Verify server mesh IP is reachable
docker exec client-a-cfg1-p1 ping -c 3 <server-mesh-ip>
```

### Server doesn't become healthy

```bash
# Check logs
docker logs wg-server-a

# Common issues:
# - Redis not reachable (check network connectivity)
# - Python path issues (verify PYTHONPATH and volume mounts)
# - Port already in use (customize SVR_DASH_PORT)
```

### ICMP ping fails on macOS

This is expected. Docker Desktop for Mac uses a VM with limited kernel
bridge support.  WireGuard handshakes (verified via `wg show`) confirm
the tunnel is working.  Run the full suite on a Linux host for ICMP tests.

### Rate limiting during API tests

The test script includes CSRF token handling and cookie persistence.
If you see rate-limit errors, increase the delay between phases:

```bash
# The script already handles rate-limit retries.
# If problems persist, reduce concurrency:
CONFIGS_PER_SERVER=1 PEERS_PER_CONFIG=1 bash scripts/mesh_test_rig.sh
```

---

## Custom Scenarios

### 5-Server Full Mesh with Heavy Load

```bash
SERVERS=5 CONFIGS_PER_SERVER=4 PEERS_PER_CONFIG=6 REPEAT=5 \
  bash scripts/mesh_test_rig.sh
```

Creates 5 servers, each with 4 configs / 6 peers = 24 clients per server,
120 total clients across the mesh, then runs 5 create/delete stress cycles.

### Minimal Smoke Test

```bash
SERVERS=2 CONFIGS_PER_SERVER=1 PEERS_PER_CONFIG=1 REPEAT=1 \
  bash scripts/mesh_test_rig.sh
```

2 servers, 1 config each, 1 peer each — fastest possible mesh validation.

### API Validation Only (CI)

```bash
API_ONLY=1 NO_BUILD=1 SERVERS=3 CONFIGS_PER_SERVER=3 PEERS_PER_CONFIG=2 \
  bash scripts/mesh_test_rig.sh
```

Skips WireGuard tunnel setup.  Ideal for CI where kernel modules may be
unavailable or tunnel setup time is a concern.

### Using docker-compose.test.yml Standalone

```bash
# Start shared infrastructure
docker compose -f docker-compose.test.yml up -d redis

# Verify
docker ps

# Tear down
docker compose -f docker-compose.test.yml down -v
```

---

## File Reference

| File                                 | Purpose                                      |
|--------------------------------------|----------------------------------------------|
| `scripts/mesh_test_rig.sh`           | Main mesh test orchestrator                  |
| `scripts/multi_client_test.sh`       | Single-server multi-client test              |
| `scripts/mesh_server_test.sh`        | Original 3-server mesh test (legacy)         |
| `scripts/test_helpers.sh`            | Shared API helpers (auth, requests, reports) |
| `docker-compose.test.yml`            | Shared test infrastructure (networks, Redis) |
| `Dockerfile.test-client`             | Alpine client image with wireguard-tools     |
| `test-results/`                      | Output directory for JSON + MD reports       |
| `docs/TEST_RIG.md`                   | This documentation                           |

---

*WireGate Mesh Test Rig — Designed for repeatable, real-world WireGuard mesh testing.*
