#!/bin/bash
# Full API hammer (test_stress.sh) — multi-hour at default tunables.
#
# Runs the stress suite (plus the full API suites) in BOTH dashboard modes:
#   - simple  (SQLite)
#   - scale   (PostgreSQL + Redis)
# run_all_tests.sh loops WG_DASHBOARD_MODES, doing a compose_recreate_wiregate
# between modes (mode 0 = compose_up, mode N>0 = recreate) — the same lifecycle
# run-all-api.sh uses.  Scale mode exercises the Postgres connection pool and
# Redis locking under the concurrent storms, which simple mode never touches.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export WG_DASHBOARD_MODES="simple scale"
export WG_SKIP_UNIT=1
export WG_RUN_STRESS=1
export WG_RUN_MESH_STRESS=1
export WG_TEARDOWN=1
export TEST_INFRA=1
export COMPOSE_PROFILES="${COMPOSE_PROFILES:-mesh}"

# ── Stress tunables (see scripts/tests/test_stress.sh) ───────────────────────
# These are HEAVY (well above the canonical defaults) but BOUNDED so the run
# completes on the shared self-hosted runner (resource_group docker-ci-host,
# ~38G disk) within the job timeout instead of running for days / filling disk.
#
# The previous "everything = 100" profile was infeasible: STRESS_CHURN_ROUNDS ×
# STRESS_CHURN_CONFIGS × STRESS_PEERS_PER_CONFIG alone was 100×100×100 = up to
# 1,000,000 peers created PER dashboard mode, run in BOTH simple AND scale, while
# STRESS_CONCURRENCY was *lowered* to 12 (throttling each wave) — so the storms
# both exploded in size and slowed down, guaranteeing a multi-day run, a 12h
# timeout, or disk exhaustion on the shared host.
#
# The profile below is roughly 2–8× the canonical defaults on every axis (a real
# hammer) yet caps churn at 6×15×20 = 1,800 peers/mode and restores the default
# parallelism (40 in-flight curls) so waves finish quickly.  Bump any knob via a
# GitLab CI variable of the same name for a one-off heavier run.
export STRESS_READ_STORM="${STRESS_READ_STORM:-800}"       # concurrent reads per read storm
export STRESS_POST_STORM="${STRESS_POST_STORM:-400}"       # concurrent "safe" POSTs
export STRESS_CHURN_ROUNDS="${STRESS_CHURN_ROUNDS:-6}"     # config-churn rounds
export STRESS_CHURN_CONFIGS="${STRESS_CHURN_CONFIGS:-15}"  # configs created per churn round
export STRESS_PEERS_PER_CONFIG="${STRESS_PEERS_PER_CONFIG:-20}"  # bulk peers added per churn config
export STRESS_JOBS_ROUNDS="${STRESS_JOBS_ROUNDS:-6}"       # peer schedule-job create/read rounds
export STRESS_JOBS_PEERS="${STRESS_JOBS_PEERS:-20}"        # peers (and per-round jobs) in the peer-jobs storm
export STRESS_WEIR_ROUNDS="${STRESS_WEIR_ROUNDS:-5}"       # traffic-weir rate-limit rounds
export STRESS_WEIR_PEERS="${STRESS_WEIR_PEERS:-12}"        # shaped peers per weir round
export STRESS_TUNNEL_ROUNDS="${STRESS_TUNNEL_ROUNDS:-8}"   # wg-tcp-tunnel enable/disable rounds
export STRESS_TUNNEL_CONFIGS="${STRESS_TUNNEL_CONFIGS:-5}" # configs cycled per tunnel round
export STRESS_CONCURRENCY="${STRESS_CONCURRENCY:-40}"      # parallelism: max in-flight curls per wave

# Async benchmark runs immediately before parallel_hammer; keep it heavy enough to
# measure throughput but below levels that wedge the socat dashboard-proxy on CI.
export ASYNC_BENCH_CONCURRENCY="${ASYNC_BENCH_CONCURRENCY:-1,10,25,50,100}"
export ASYNC_BENCH_REQUESTS="${ASYNC_BENCH_REQUESTS:-120}"

# Teardown safety net: if run_all_tests.sh dies before installing its own
# cleanup, the stack must not outlive this job (fixed ports block the next one).
source scripts/test_helpers.sh
cleanup() { compose_down; }
trap cleanup EXIT

bash scripts/tests/run_all_tests.sh
