# Merging `oxidized` into `main`

> **Historical note (WireGate 3.0):** this page records the V2 `oxidized` branch merge and is kept for release archaeology. Current builds are pure Rust + Dioxus; use [INSTALLATION.md](INSTALLATION.md), [ARCHITECTURE.md](ARCHITECTURE.md), and [CI.md](CI.md) instead.

Status: **historical** — the V2 `orangutan-v2.0.1` merge completed; commands below reference removed Python/Vue build paths.

Checklist for landing the oxidized branch. Run these steps from a clean working tree on `oxidized`.

## Pre-merge verification

```bash
# 1. Integration tests against the live compose stack
bash scripts/tests/run_all_tests.sh

# 2. Hammer stress (ports 2524/2525)
NO_LIFECYCLE=1 bash scripts/tests/test_stress.sh

# 3. Mesh stress (72/72 assertions, 20-node scale)
NO_LIFECYCLE=1 bash scripts/tests/test_mesh_stress.sh

# 4. Optional benchmarks
bash scripts/benchmark/run_all_benchmarks.sh

# 5. Rust workspace tests
bash scripts/tests/test_rust.sh

# 6. Traffic-weir unit/integration tests
bash scripts/tests/traffic_weir/run-all-tests.sh

# 7. Optional: production image build (historical V2 path)
# DOCKER_BUILDKIT=1 docker build -f Dockerfile.nonroot -t wiregate:oxidized-test .
```

Tear down when finished:

```bash
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v
```

## Merge steps

```bash
git checkout main
git pull origin main
git merge oxidized --no-ff -m "Merge branch 'oxidized' — orangutan-v2.0.1 perf, mesh stress, batch weir APIs"
```

Resolve any conflicts (likely in Dockerfiles, compose files, or frontend lockfiles), then re-run the verification commands above on the merged result.

## Post-merge

1. **Tag the release**: `orangutan-v2.0.1` matches `Settings.dashboard_version` and [CHANGELOG.md](CHANGELOG.md).
2. **Publish Docker images** as `noxcis/wiregate:orangutan-v2.0.1` and `noxcis/wiregate:latest`, built from `Dockerfile.nonroot`.
3. **Update Docker Hub** readme if the published tag changes — see [DockerHubReadMe.md](DockerHubReadMe.md).
4. **Delete the branch** after merge: `git push origin --delete oxidized` (when ready).

## Breaking changes vs `main`

| Area | Change |
|------|--------|
| Native binaries | Go/C++ `healthcheck`, `torflux`, `traffic-weir`, `wg-tcp-tunnel` removed; Rust replacements in `Src/rust/` |
| Bare-metal build | `make go-bins` → `make rust-bins`; requires Rust toolchain |
| Python deps | Install from hash-pinned `requirements.lock`, not `requirements.txt` |
| Health probe | Containers use `/WireGate/healthcheck --dashboard` instead of `curl` |
| License | GPL-3.0-or-later |

## Additive changes in oxidized (v2.0.1)

| Area | Change |
|------|--------|
| Traffic Weir API | `POST /api/set_peer_rate_limits_batch`, `POST /api/remove_peer_rate_limits_batch` |
| Multi-worker | `UVICORN_WORKERS > 1` requires Redis (`WorkerCoordination` pub/sub) |
| Mesh | `MESH_PEER_ENDPOINT` for multi-host mesh peer endpoints; default `127.0.0.1` for same-host |

## Known limitations

- Mesh traffic verification assumes same-host deployment unless `MESH_PEER_ENDPOINT` is set per host.
- Multi-worker mode without Redis silently falls back to one worker at startup.

## Files intentionally excluded from merge

Agent session logs (`REFRACT_HIST.md`, `cursor_pyoxidizer_vs_nukita_comparison.md`) are gitignored and should not be re-added.
