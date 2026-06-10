#!/bin/bash
# =============================================================================
# WireGate integration smoke test — hermetic
# =============================================================================
#
# A focused end-to-end smoke test: boots a fresh WireGate (+Redis) via the
# shared lifecycle helpers in test_helpers.sh, verifies the frontend SPA is
# served and the core API surface works (read endpoints + a full create →
# peer → delete CRUD cycle), then tears the container down.
#
# This now shares the container lifecycle and the jq-free, logged request layer
# with scripts/tests/run_all_tests.sh (no duplicated boot/auth logic, no jq).
# For the full per-endpoint suite, use scripts/tests/run_all_tests.sh instead.
#
# Usage:
#   scripts/integration_test.sh
#
# Environment:
#   WG_TEST_PORT        Host/container port (default: 16061 — distinct from the
#                       run_all_tests default of 16060 so both can coexist)
#   WG_TEST_IMAGE       WireGate test image (default: wiregate-test-deps:latest)
#   TEST_USERNAME / TEST_PASSWORD   Dashboard credentials (default admin/admin)
#   KEEP_CONTAINERS=1   Leave the container running after the run
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"

# Use a distinct container/port/session so this can run alongside the suite runner.
export WG_TEST_CONTAINER="${WG_TEST_CONTAINER:-wiregate-integration-test}"
export WG_TEST_PORT="${WG_TEST_PORT:-16061}"
export COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_integration_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_integration_csrf_token.txt}"

source "$SCRIPT_DIR/test_helpers.sh"

init_suite "integration"

cleanup() {
    wiregate_down
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}
trap cleanup EXIT

# ── Boot ─────────────────────────────────────────────────────────────────────
if ! docker image inspect "$WG_TEST_IMAGE" >/dev/null 2>&1; then
    echo -e "${RED}Test image ${WG_TEST_IMAGE} not found.${NC}" >&2
    echo "Build it first:  docker build -t ${WG_TEST_IMAGE} ." >&2
    exit 1
fi

wiregate_up
if ! wiregate_wait_healthy 90; then
    echo -e "${RED}Aborting: WireGate never became healthy.${NC}" >&2
    exit 1
fi

echo ""
echo "=== Authenticating ==="
authenticate || { echo -e "${RED}Authentication failed${NC}" >&2; exit 1; }
echo "Authenticated."

# ── Frontend SPA ─────────────────────────────────────────────────────────────
echo ""
echo "=== Frontend tests ==="
api GET "/"
assert_http "Frontend SPA serves index.html" "200"
if body_contains '<div id="app"' && body_contains "assets"; then
    test_pass "Frontend SPA has Vue mount point and asset references"
else
    test_fail "Frontend SPA has Vue mount point and asset references" \
        "missing app div or script assets ($(_ctx))"
fi

# ── Core read endpoints ──────────────────────────────────────────────────────
echo ""
echo "=== Core API tests ==="
for ep in \
    "/api/getConfigurations" \
    "/api/getDashboardConfiguration" \
    "/api/getDashboardVersion" \
    "/api/getDashboardTheme" \
    "/api/threadPool/status" \
    "/api/processPool/status" \
    "/api/wgtcptunnel/status"; do
    api GET "$ep"
    assert_ok "GET $ep"
done

# API keys may be disabled — verify the endpoint responds correctly either way.
api GET "/api/getDashboardAPIKeys"
assert_well_formed "GET /api/getDashboardAPIKeys"

# ── CRUD cycle: create config → add peer → delete config ─────────────────────
echo ""
echo "=== CRUD smoke (create → peer → delete) ==="
# Config name must be <=15 chars (IFNAMSIZ).
TEST_CONFIG="it_$(date +%s | cut -c6-)"

api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${TEST_CONFIG}\",\"Address\":\"10.99.0.1/24\",\"ListenPort\":51820,\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
assert_ok "POST /api/addConfiguration creates test config"

api GET "/api/getConfigurations"
assert_body_contains "New config appears in list" "$TEST_CONFIG"

api POST "/api/addPeers/${TEST_CONFIG}" \
    '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}'
assert_ok "POST /api/addPeers creates a peer"

api POST "/api/deleteConfiguration" "{\"Name\":\"${TEST_CONFIG}\"}"
assert_ok "POST /api/deleteConfiguration removes test config"

api GET "/api/getConfigurations"
refute_body_contains "Deleted config gone from list" "$TEST_CONFIG"

finish_suite "Integration Smoke"
exit $?
