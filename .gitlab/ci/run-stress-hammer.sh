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
export WG_RUN_MESH_STRESS=0
export WG_TEARDOWN=1
export TEST_INFRA=1

# ── Stress tunables (see scripts/tests/test_stress.sh) ───────────────────────
# Every count/iteration knob is pinned to 100 (read/post storm sizes, churn
# rounds×configs, peers-per-config, peer-jobs rounds×peers, weir rounds×peers,
# tunnel rounds×configs) and STRESS_CONCURRENCY (max in-flight curls per wave —
# the parallelism/worker knob) to 12.
export STRESS_READ_STORM=100        # concurrent reads per read storm
export STRESS_POST_STORM=100        # concurrent "safe" POSTs
export STRESS_CHURN_ROUNDS=100      # config-churn rounds
export STRESS_CHURN_CONFIGS=100     # configs created per churn round
export STRESS_PEERS_PER_CONFIG=100  # bulk peers added per churn config
export STRESS_JOBS_ROUNDS=100       # peer schedule-job create/read rounds
export STRESS_JOBS_PEERS=100        # peers (and per-round jobs) in the peer-jobs storm
export STRESS_WEIR_ROUNDS=100       # traffic-weir rate-limit rounds
export STRESS_WEIR_PEERS=100        # shaped peers per weir round
export STRESS_TUNNEL_ROUNDS=100     # wg-tcp-tunnel enable/disable rounds
export STRESS_TUNNEL_CONFIGS=100    # configs cycled per tunnel round
export STRESS_CONCURRENCY=12        # parallelism: max in-flight curls per wave

bash scripts/tests/run_all_tests.sh
