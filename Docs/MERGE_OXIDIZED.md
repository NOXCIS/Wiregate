# Merging `oxidized` into `main`

Checklist for landing the oxidized branch. Run these steps from a clean working tree on `oxidized`.

## Pre-merge verification

```bash
# 1. Integration tests against the live compose stack
bash scripts/tests/run_all_tests.sh

# 2. Rust workspace tests
bash scripts/tests/test_rust.sh

# 3. Traffic-weir unit/integration tests
bash scripts/tests/traffic_weir/run-all-tests.sh

# 4. Optional: Nuitka production image build
DOCKER_BUILDKIT=1 docker build -f Dockerfile.nonroot.Nuitka -t wiregate:oxidized-test .
```

Tear down when finished:

```bash
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v
```

## Merge steps

```bash
git checkout main
git pull origin main
git merge oxidized --no-ff -m "Merge branch 'oxidized' — Rust native services and container hardening"
```

Resolve any conflicts (likely in Dockerfiles, compose files, or frontend lockfiles), then re-run the verification commands above on the merged result.

## Post-merge

1. **Tag the release**: `orangutan-v2.0.0` matches `Settings.dashboard_version` and [CHANGELOG.md](CHANGELOG.md) — production V2, not a beta.
2. **Publish Docker images** as `noxcis/wiregate:orangutan-v2.0.0` and `noxcis/wiregate:latest`, built from `Dockerfile.nonroot.Nuitka` (recommended) or `Dockerfile.nonroot` (compose default).
3. **Update Docker Hub** readme if the published tag changes — see [DockerHubReadMe.md](DockerHubReadMe.md).
4. **Delete the branch** after merge: `git push origin --delete oxidized` (when ready).

## Breaking changes vs `main`

| Area | Change |
|------|--------|
| Native binaries | Go/C++ `healthcheck`, `torflux`, `traffic-weir`, `wg-tcp-tunnel` removed; Rust replacements in `Src/rust/` |
| Bare-metal build | `make go-bins` → `make rust-bins`; requires Rust toolchain |
| Python deps | Install from hash-pinned `requirements.lock`, not `requirements.txt` |
| Health probe | Containers use `/WireGate/healthcheck --dashboard` instead of `curl` |
| License | Apache 2.0 (was MIT on older `main` README) |

## Files intentionally excluded from merge

Agent session logs (`REFRACT_HIST.md`, `cursor_pyoxidizer_vs_nukita_comparison.md`) are gitignored and should not be re-added.
