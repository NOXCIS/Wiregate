#!/bin/bash
# Hammer wrapper — re-run dual-mode max-stress with the AsyncDataBaseManager fixes.
set -euo pipefail
cd /home/nemo/Documents/GitHub/Wiregate

export WG_ENV_FILE=/home/nemo/Documents/GitHub/Wiregate/test-results/wg-test.env
export WG_DASHBOARD_MODES="simple scale"
export WG_RUN_STRESS=1
export TEST_INFRA=1
export WG_RUST_TC=1
export COMPOSE_PROFILES=mesh

export STRESS_CHURN_CONFIGS=100
export STRESS_CHURN_ROUNDS=12
export STRESS_CONCURRENCY=12
export STRESS_JOBS_PEERS=100
export STRESS_JOBS_ROUNDS=100
export STRESS_PEERS_PER_CONFIG=100
export STRESS_POST_STORM=100
export STRESS_READ_STORM=100
export STRESS_RECOVER_WAIT=30
export STRESS_SETTLE_SEC=5
export STRESS_TUNNEL_CONFIGS=100
export STRESS_TUNNEL_ROUNDS=100
export STRESS_WEIR_PEERS=100
export STRESS_WEIR_ROUNDS=100

echo "=== HAMMER FIXED START $(date -Iseconds) ==="
echo "PID=$$"
echo "WG_DASHBOARD_MODES=${WG_DASHBOARD_MODES}"
echo "WG_RUN_STRESS=${WG_RUN_STRESS}"
echo "=========================================="

bash scripts/tests/run_all_tests.sh
rc=$?

echo "=== HAMMER FIXED END $(date -Iseconds) EXIT_CODE=${rc} ==="
exit $rc
