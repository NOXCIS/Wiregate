# WireGate CI/CD Pipeline

GitLab CI runs the same test harness documented in [TEST_RIG.md](TEST_RIG.md) against
the production `Dockerfile.nonroot` image and `docker-compose.test.yml` overlay.
Configuration lives in [`.gitlab-ci.yml`](../.gitlab-ci.yml); helper scripts are under
[`.gitlab/ci/`](../.gitlab/ci/).

Project: [gitlab.com/Noxcis/Wiregate](https://gitlab.com/Noxcis/Wiregate)

---

## Pipeline stages

| Stage | Job | Local equivalent | Trigger |
|-------|-----|------------------|---------|
| **lint** | `lint:syntax` | `bash .gitlab/ci/lint.sh` (shell syntax + Rust manifest check) | Every MR / push to `main` or `oxidized` |
| **build** | `build:docker` | `docker compose -f docker-compose.yml -f docker-compose.test.yml build wiregate` | Every MR / push |
| **test-unit** | `test-unit:rust` | `bash scripts/tests/test_rust.sh` | Every MR / push |
| **test-unit** | `test-unit:frontend` | `bash scripts/tests/test_frontend.sh` (Dioxus UI tests + WASM build) | Every MR / push |
| **test-api** | `test-api:simple` | `WG_DASHBOARD_MODES=simple WG_SKIP_UNIT=1 WG_TEARDOWN=1 bash scripts/tests/run_all_tests.sh` | Every MR / push |
| **test-api-scale** | `test-api:scale` | Same runner with `WG_DASHBOARD_MODES=scale` | Every MR / push (`allow_failure: true`) |
| **benchmark** | `benchmark:simple` | `bash scripts/benchmark/run_all_benchmarks.sh simple` | Every MR / push (`allow_failure: true`, ~2 min) |
| **stress** | `stress:hammer` | `WG_RUN_STRESS=1 WG_SKIP_UNIT=1 bash scripts/tests/run_all_tests.sh` | **Manual only** (multi-hour at default tunables) |
| **stress** | `stress:mesh` | `COMPOSE_PROFILES=mesh bash .gitlab/ci/run-mesh-stress.sh` | **Manual only** |
| **test-api** | `test-api:cloudflare` | `WG_CF_E2E=1 bash scripts/tests/run_suite.sh cloudflare_tunnel` against a simple-mode stack | **Manual only** (requires masked `CF_API_TOKEN` / `CF_ACCOUNT_ID` / `CF_ZONE_ID` CI variables; `allow_failure`) |
| **package** | `package:desktop:linux` | `bash scripts/build-desktop-installer.sh --types "deb,appimage"` | Version tags (automatic) or manual on the default branch |
| **report** | `report:aggregate` | `bash .gitlab/ci/generate-report.sh` | Every MR / push (`when: always`, runs last) |

Only **stress** jobs (`stress:hammer`, `stress:mesh`) are manual; all other jobs run on every MR / push to `main` or `oxidized`.

---

## Runner requirements

WireGate tests start a real compose stack with WireGuard (`NET_ADMIN`, `/dev/net/tun`,
`/lib/modules`). A **self-hosted** runner with tag `docker` is required.

### Shell executor (default — group runner 51479162, host `docker-ci`)

The project defaults to `WG_CI_EXECUTOR=shell`. Jobs tagged `docker` run directly on the
Debian host and call `docker` / `docker compose` via `/var/run/docker.sock`. No job `image:`
or DinD service is used.

Host prerequisites:

- `git`, `bash`, `curl`, `python3`, `docker`, `docker compose`
- Rust 1.90+ with `cargo`, `rustup`, and the `wasm32-unknown-unknown` target
- Dioxus CLI 0.7.10 (`test-unit:frontend` installs it when missing)
- `gitlab-runner` user in the `docker` group

`python3` is used only by test/report harness scripts; it is not part of the
WireGate image or application runtime.

Example `config.toml` excerpt:

```toml
[[runners]]
  name = "docker-ci"
  url = "https://gitlab.com/"
  token = "…"
  executor = "shell"
  environment = ["FF_NETWORK_PER_BUILD=1"]
  [runners.cache]
    MaxUploadedArchiveSize = 0
```

Register with tag `docker` (GitLab group runner **51479162** on host `docker-ci`).

Compose jobs use `resource_group: wiregate-host-docker` so only one stack runs at a
time on the shared host (fixed `container_name` values in compose files).


### Passwordless sudo for `gitlab-runner` (docker-ci)

Pipeline scripts under `.gitlab/ci/` and `.gitlab-ci.yml` do **not** invoke `sudo` today;
`fix-perms` and `ci-cleanup-stack.sh` reclaim root-owned workspace files with
`docker run … alpine chown` while `gitlab-runner` is in the `docker` group. On **docker-ci**,
optional **least-privilege** NOPASSWD rules avoid password prompts if you add host-side
cleanup or need `sudo docker` when the socket policy changes.

Create `/etc/sudoers.d/gitlab-runner-wiregate` (mode `0440`) with:

```sudoers
# WireGate GitLab CI — group runner 51479162 on docker-ci
Defaults:gitlab-runner !requiretty
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/docker
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/chown
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/chmod
```

Install as root on **docker-ci** (visudo-safe):

```bash
sudo install -o root -g root -m 0440 /dev/stdin /etc/sudoers.d/gitlab-runner-wiregate <<'EOF'
# WireGate GitLab CI — group runner 51479162 on docker-ci
Defaults:gitlab-runner !requiretty
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/docker
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/chown
gitlab-runner ALL=(ALL) NOPASSWD: /usr/bin/chmod
EOF
sudo visudo -cf /etc/sudoers.d/gitlab-runner-wiregate
sudo -u gitlab-runner sudo -n docker ps
sudo -u gitlab-runner sudo -n chown --help >/dev/null
```

Do **not** grant `NOPASSWD: ALL`. Extend the file only when a new CI script uses a
specific privileged command, then re-run `visudo -cf`.

### Docker executor + DinD (optional)

Set CI variable `WG_CI_EXECUTOR=docker` and change compose jobs in `.gitlab-ci.yml` to
`extends: .docker_dind` instead of `.docker_shell`. Requires a **privileged** Docker
executor with the **docker:dind** service:

```toml
[[runners]]
  executor = "docker"
  environment = ["FF_NETWORK_PER_BUILD=1"]

  [runners.docker]
    privileged = true
    volumes = ["/certs/client", "/cache"]
```

Shared GitLab.com SaaS runners are **not** suitable for the compose/API jobs unless you
provide a self-hosted privileged runner.

---

## CI variables

| Variable | Default | Purpose |
|----------|---------|---------|
| `WG_CI_RUNNER_TAG` | `docker` | Runner tag for compose/build jobs |
| `WG_CI_EXECUTOR` | `shell` | `shell` = host docker; `docker` = DinD job image |
| `WG_TEARDOWN` | `1` | Tear compose stack down after API jobs |
| `TEST_INFRA` | `1` (in API scripts) | Enable Mailpit + OpenLDAP sidecars |
| `COMPOSE_PROFILES` | unset (`mesh` in mesh stress job) | Optional second node for mesh E2E |

No repository secrets are required for the public test stack. Credentials come from
`example.env.txt` (copied to `.env` at job start) with passwords aligned to
`configs/redis/redis.conf`. Do **not** commit real `.env` files.

Optional overrides (set in GitLab **Settings → CI/CD → Variables**):

| Variable | When to set |
|----------|-------------|
| `WG_HEALTH_WAIT` | Slow runners; increase health poll timeout (seconds) |
| `WG_RUST_TC` | Set `0` to skip traffic-weir linux-tc tests on minimal runners |
| `STRESS_*` / `MESH_*` | Tune hammer/mesh jobs when triggering manually |
| `CF_API_TOKEN` (masked) | Run the manual `test-api:cloudflare` job (Cloudflare Tunnel:Edit + DNS:Edit, zone-scoped) |
| `CF_ACCOUNT_ID` / `CF_ZONE_ID` (masked) | Required by `test-api:cloudflare` |
| `CF_ENC_KEY` (masked) | At-rest encryption master key for dashboard-stored CF secrets |

The Cloudflare suite skips itself when `WG_CF_E2E` is unset, so pipelines
without the `CF_*` variables are unaffected. When the manual
`test-api:cloudflare` job runs with the variables set, it writes them into
the stack's `.env` before `compose_up` (the container reads its environment
from `./.env` via `env_file`); `printf` keeps the values out of the job log.

---

## Artifacts

On completion (or failure), jobs upload:

- `test-results/**/*.json` — per-suite pass/fail/skip counts
- `test-results/**/logs/` — full curl request/response logs
- `test-results/benchmarks/` — benchmark summary JSON (benchmark job)
- `scripts/tests/traffic_weir/coverage_reports/` — traffic-weir llvm-cov HTML +
  `cobertura.xml` / `lcov.info` / `summary.txt` (wired to GitLab's coverage UI)

Artifacts expire after one week (benchmarks: two weeks).

### Consolidated report package (`report:aggregate`)

A final **`report`** stage job (`report:aggregate`) runs **last**, after every
test / benchmark / stress job in the pipeline. It `needs:` all of them
(`optional: true`, `when: always`) so it always runs — even when suites fail —
and pulls their artifacts (each upstream job uses `artifacts:when: always`, so
the artifacts exist on failure too).

`.gitlab/ci/generate-report.sh` collects the raw artifacts and drives
`.gitlab/ci/gen_report.py` (stdlib-only) to produce a single downloadable
package under `report/`:

- `report/index.html` — browsable summary index (verdict, per-suite pass/fail,
  coverage %, benchmark numbers)
- `report/SUMMARY.md` — the same summary in Markdown, with a failures list
- `report/junit.xml` — combined JUnit (surfaced via `artifacts:reports:junit`)
- `report/coverage/` — traffic-weir HTML + `cobertura.xml`
  (surfaced via `artifacts:reports:coverage_report`)
- `report/rollup.json` — machine-readable totals
- `report/artifacts/` — a copy of every raw `test-results/` file + logs

The package expires after **4 weeks**. Download it from the pipeline's
`report:aggregate` job (**Job artifacts → Download** / **Browse**), or via the
API:

```bash
curl --header "PRIVATE-TOKEN: <token>" \
  "https://gitlab.com/api/v4/projects/<id>/jobs/artifacts/<ref>/download?job=report:aggregate" \
  --output report.zip
```

The generator is defensive: a missing or malformed artifact is summarised in
the report rather than failing it, so `report:aggregate` never breaks the
pipeline on its own.

---

## Triggering manual jobs

1. Open the pipeline for your branch or MR on GitLab.
2. Click the **play** button on `stress:hammer` or `stress:mesh`.

Hammer stress (`stress:hammer`) runs the full `test_stress.sh` suite via
`WG_RUN_STRESS=1`. At default tunables this can take **hours**; use only on protected
branches or before release merges.

Mesh stress (`stress:mesh`) enables `COMPOSE_PROFILES=mesh`, brings up `wiregate-node-b`,
and runs `scripts/tests/test_mesh_stress.sh` (default ~2–5 minutes at 20 nodes).

---

## Local dry-run (approximate CI)

```bash
# Lint (same as lint:syntax job)
bash .gitlab/ci/lint.sh

# Consolidated API suites (same as test-api:core — simple + scale + tunnels)
bash .gitlab/ci/run-all-api.sh

# Mesh stress (same as stress:mesh)
bash .gitlab/ci/run-mesh-stress.sh
```

Validate pipeline YAML before push:

```bash
glab ci lint
# or: curl --header "Content-Type: application/yaml" \
#   --data-binary @.gitlab-ci.yml \
#   "https://gitlab.com/api/v4/ci/lint?include_merged_yaml=true"
```

---

## Mapping to merge checklist

See [MERGE_OXIDIZED.md](MERGE_OXIDIZED.md) for pre-merge verification. CI covers:

| Merge checklist item | CI job |
|---------------------|--------|
| `run_all_tests.sh` | `test-api:simple` (+ manual `test-api:scale`) |
| `test_stress.sh` | Manual `stress:hammer` |
| `test_mesh_stress.sh` | Manual `stress:mesh` |
| `run_all_benchmarks.sh` | Manual/scheduled `benchmark:simple` |
| `test_rust.sh` | `test-unit:rust` |
| Frontend vitest | `test-unit:frontend` |

---

## Troubleshooting

**Docker daemon not reachable (shell)** — confirm `docker ps` works as the `gitlab-runner`
user, the socket is at `/var/run/docker.sock`, and `WG_CI_EXECUTOR=shell`.

**Docker daemon not reachable (DinD)** — confirm runner `privileged = true`, DinD service
alias `docker`, `WG_CI_EXECUTOR=docker`, and `DOCKER_HOST=tcp://docker:2376`.

**`apk: command not found` or `apt-get: Permission denied`** — job is using the DinD
template on a shell runner; ensure `WG_CI_EXECUTOR=shell` and jobs extend `.docker_shell`.

**Health timeout on `test-api:simple`** — inspect job logs for `wiregate` service; try
`WG_HEALTH_WAIT=300`. Host ARP issues described in [TEST_RIG.md](TEST_RIG.md) can affect
runners that reuse network namespaces.

**Rate-limit or tunnel tests skip** — expected when `traffic-weir` or kernel `tc` support
is missing; skips are recorded in JSON, not failures.

**Port conflicts** — ensure no other stack binds `6060`, `6061`, or `4430–4433` on the runner host.
