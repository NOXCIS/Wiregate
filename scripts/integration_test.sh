#!/bin/bash
# =============================================================================
# WireGate integration smoke test — live compose stack
# =============================================================================
#
# A focused end-to-end smoke test against the LIVE compose stack: verifies the
# frontend SPA is served and the core API surface works (read endpoints + a
# full create → peer → delete CRUD cycle).
#
# It shares the jq-free, logged request layer with scripts/tests/run_all_tests.sh
# (no duplicated auth logic, no jq).  If the live `wiregate` container isn't up
# yet it brings the stack up via docker compose and leaves it running.  For the
# full per-endpoint suite, use scripts/tests/run_all_tests.sh instead.
#
# Usage:
#   scripts/integration_test.sh
#
# Environment:
#   WG_TEST_PORT        Dashboard port (default 6060)
#   TEST_USERNAME / TEST_PASSWORD   Dashboard credentials (default: WGD_USER /
#                       WGD_PASS from .env)
#   NO_LIFECYCLE=1      Never bring the stack up; run against TEST_APP_URL as-is
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"

export COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_integration_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_integration_csrf_token.txt}"

source "$SCRIPT_DIR/test_helpers.sh"

init_suite "integration"

cleanup() {
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}
trap cleanup EXIT

# ── Boot ─────────────────────────────────────────────────────────────────────
# Run against the live stack.  If it isn't healthy yet (and we're allowed to
# manage it), bring it up and leave it running.
if ! compose_wait_healthy 5; then
    if [ "${NO_LIFECYCLE:-0}" = "1" ]; then
        echo -e "${RED}No healthy WireGate at ${TEST_APP_URL} (NO_LIFECYCLE=1).${NC}" >&2
        exit 1
    fi
    compose_up
    if ! compose_wait_healthy 180; then
        echo -e "${RED}Aborting: WireGate never became healthy.${NC}" >&2
        exit 1
    fi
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
if body_contains '<div id="main"' && body_contains "/assets/"; then
    test_pass "Frontend SPA has Dioxus mount point and asset references"
else
    test_fail "Frontend SPA has Dioxus mount point and asset references" \
        "missing main div or WASM/JS assets ($(_ctx))"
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
