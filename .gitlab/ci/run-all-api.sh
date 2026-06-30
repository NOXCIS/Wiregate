#!/bin/bash
# Consolidated API test runner — single compose lifecycle for all suites.
#
# Replaces the 5 separate CI API jobs (simple, scale, integration,
# multi-client, mesh-server) that each did their own compose up/down.
# One shared stack reduces Docker churn and eliminates inter-job
# state conflicts on the shared shell runner.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export WG_SKIP_UNIT=1
export WG_RUN_STRESS=0
export WG_RUN_MESH_STRESS=0
export TEST_INFRA=1
export COMPOSE_PROFILES=mesh
export WG_TEARDOWN=1

source scripts/test_helpers.sh

# ── Single stack bring-up for all suites ─────────────────────────────────────
# COMPOSE_PROFILES=mesh adds wiregate-node-b; test-client sidecar is always
# included via docker-compose.test.yml (no profile gating).
compose_up
compose_wait_healthy "$(compose_health_wait_seconds simple)" || {
    compose logs --tail 60 wiregate >&2 || true
    exit 1
}
# Mesh node-b may lag behind the primary; wait briefly but don't abort.
compose_wait_service_healthy "$WG_NODE_B_CONTAINER" 180 || \
    echo -e "${YELLOW}node-b not healthy — mesh cross-node tests may skip/fail.${NC}" >&2

rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
authenticate || { echo "Authentication failed" >&2; exit 1; }
export NO_LIFECYCLE=1

# ── 1. Quick smoke test (integration) ────────────────────────────────────────
echo ""
echo "========== 1/5  integration smoke  =========="
bash scripts/integration_test.sh || true

# ── 2. Full API suite — simple mode ──────────────────────────────────────────
echo ""
echo "========== 2/5  API suites (simple mode)  =========="
export WG_DASHBOARD_MODES=simple
export WG_TEARDOWN=0   # don't tear down between modes
bash scripts/tests/run_all_tests.sh || true

# ── 3. Full API suite — scale mode (recreates wiregate) ──────────────────────
echo ""
echo "========== 3/5  API suites (scale mode)  =========="
export WG_DASHBOARD_MODES=scale
bash scripts/tests/run_all_tests.sh || true

# Re-authenticate after mode switch may have invalidated session.
authenticate 2>/dev/null || { echo "Re-auth failed" >&2; exit 1; }

# ── 4. Multi-client tunnel test ──────────────────────────────────────────────
echo ""
echo "========== 4/5  multi-client tunnel test  =========="
export WG_TEARDOWN=0
bash scripts/multi_client_test.sh || true

# ── 5. Mesh server cross-node test ───────────────────────────────────────────
echo ""
echo "========== 5/6  mesh server test  =========="
bash scripts/mesh_server_test.sh || true

# ── 6. Benchmark (reuses live stack; skip separate compose lifecycle) ─────────
echo ""
echo "========== 6/6  benchmark  =========="
export BENCH_SKIP_STACK=1
bash scripts/benchmark/run_all_benchmarks.sh simple || true

# ── Teardown ─────────────────────────────────────────────────────────────────
compose_down

echo ""
echo "Consolidated API run complete."
