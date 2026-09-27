#!/bin/bash
# Consolidated API test runner — single compose lifecycle for all suites.
#
# Replaces the 5 separate CI API jobs (simple, scale, integration,
# multi-client, mesh-server) that each did their own compose up/down.
# One shared stack reduces Docker churn and eliminates inter-job
# state conflicts on the shared shell runner.
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh || { echo "FAILED: prepare-env.sh" >&2; exit 1; }

export WG_SKIP_UNIT=1
export WG_RUN_STRESS=1
export WG_RUN_MESH_STRESS=1
export TEST_INFRA=1
export COMPOSE_PROFILES=mesh
export WG_TEARDOWN=1

# shellcheck source=../../scripts/test_helpers.sh
source scripts/test_helpers.sh || { echo "FAILED: source test_helpers.sh" >&2; exit 1; }

# Guarantee teardown even on early exits (bring-up/health/auth failures) —
# leftover stacks hold fixed host ports and poison the next job on this slot.
cleanup() { compose_down; }
trap cleanup EXIT

FAILED=0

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

# ── 1. Quick smoke test (integration) ────────────────────────────────────────
echo ""
echo "========== 1/5  integration smoke  =========="
bash scripts/integration_test.sh || { echo "FAILED: integration smoke" >&2; FAILED=$((FAILED + 1)); }

# ── 2. Full API suite — simple mode ──────────────────────────────────────────
echo ""
echo "========== 2/5  API suites (simple mode)  =========="
export WG_DASHBOARD_MODES=simple
export WG_TEARDOWN=0   # don't tear down between modes
bash scripts/tests/run_all_tests.sh || { echo "FAILED: API suites (simple mode)" >&2; FAILED=$((FAILED + 1)); }

# ── 3. Full API suite — scale mode (recreates wiregate) ──────────────────────
echo ""
echo "========== 3/5  API suites (scale mode)  =========="
export WG_DASHBOARD_MODES=scale
export DASHBOARD_TYPE=scale
export NO_LIFECYCLE=1
export WG_TEARDOWN=0
# Switch the stack from simple to scale mode (recreates wiregate with DASHBOARD_TYPE=scale).
compose_recreate_wiregate
if ! compose_wait_healthy "$(compose_health_wait_seconds scale)"; then
    compose logs --tail 60 wiregate >&2 || true
    echo "FAILED: scale mode health check" >&2
    FAILED=$((FAILED + 1))
fi
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
authenticate 2>/dev/null || { echo "FAILED: re-auth for scale mode" >&2; FAILED=$((FAILED + 1)); }
bash scripts/tests/run_all_tests.sh || { echo "FAILED: API suites (scale mode)" >&2; FAILED=$((FAILED + 1)); }

# Re-authenticate after mode switch may have invalidated session.
authenticate 2>/dev/null || { echo "Re-auth failed after scale mode" >&2; FAILED=$((FAILED + 1)); }

# A frozen event loop does not recover for later suites on the same stack.
# Scale mode already recreated the container above; if it is still dead here,
# multi-client and mesh would only stack curl timeouts.
dashboard_accepting() {
    local code
    code="$(curl "${CURL_BASE_OPTS[@]}" --max-time 5 -o /dev/null -w '%{http_code}' \
        "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")"
    [ "$code" = "200" ]
}

# ── 4. Multi-client tunnel test ──────────────────────────────────────────────
echo ""
echo "========== 4/5  multi-client tunnel test  =========="
export WG_TEARDOWN=0
export NO_LIFECYCLE=1
if dashboard_accepting; then
    bash scripts/multi_client_test.sh || { echo "FAILED: multi-client tunnel test" >&2; FAILED=$((FAILED + 1)); }
else
    _kind="$(wg_container_liveness)"
    wg_capture_forensics "skip-multi-client" || true
    echo "FAILED: multi-client tunnel test (skipped: dashboard ${_kind})" >&2
    FAILED=$((FAILED + 1))
fi

# ── 5. Mesh server cross-node test ───────────────────────────────────────────
echo ""
echo "========== 5/5  mesh server test  =========="
export NO_LIFECYCLE=1
if dashboard_accepting; then
    bash scripts/mesh_server_test.sh || { echo "FAILED: mesh server test" >&2; FAILED=$((FAILED + 1)); }
else
    _kind="$(wg_container_liveness)"
    wg_capture_forensics "skip-mesh-server" || true
    echo "FAILED: mesh server test (skipped: dashboard ${_kind})" >&2
    FAILED=$((FAILED + 1))
fi

# NOTE: Performance benchmarks are intentionally NOT run here.  They are slow
# (~10 min) and timing-sensitive, so they belong in the scheduled/manual
# `benchmark:simple` job — this consolidated job is a correctness gate that
# must pass fast on every push.

# ── Teardown ─────────────────────────────────────────────────────────────────
compose_down

echo ""
if [ "$FAILED" -gt 0 ]; then
    echo -e "${RED}${FAILED} test suite(s) failed${NC}"
else
    echo -e "${GREEN}All test suites passed${NC}"
fi
echo "Consolidated API run complete."
exit "$FAILED"
