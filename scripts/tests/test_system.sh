#!/bin/bash
# System Status and Dashboard API tests (jq-free, logged, strict)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "system"

echo "=========================================="
echo "System Status and Dashboard API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── System status ────────────────────────────────────────────────────────────
api GET "/api/systemStatus"
if assert_ok "Get system status"; then
    assert_field_present "System status includes data" "data"
fi

# ── Dashboard configuration ──────────────────────────────────────────────────
api GET "/api/getDashboardConfiguration"
if assert_ok "Get dashboard configuration"; then
    assert_field_present "Dashboard configuration includes data" "data"
fi

# ── Dashboard update check ───────────────────────────────────────────────────
# The update check can legitimately report status=false (no update / check in
# progress); verify it responds correctly, not a specific verdict.
api GET "/api/getDashboardUpdate"
assert_well_formed "Get dashboard update"

# ── Dashboard version ────────────────────────────────────────────────────────
api GET "/api/getDashboardVersion"
if assert_ok "Get dashboard version"; then
    assert_field_present "Dashboard version includes data" "data"
fi

# ── Dashboard proto ──────────────────────────────────────────────────────────
api GET "/api/getDashboardProto"
assert_ok "Get dashboard proto"

# ── Update dashboard configuration item ──────────────────────────────────────
api POST "/api/updateDashboardConfigurationItem" '{"section":"Other","key":"test_key","value":"test_value"}'
assert_ok "Update dashboard configuration item"

# ── Update dashboard configuration item with missing fields (must be rejected) ─
api POST "/api/updateDashboardConfigurationItem" '{"key":"test_key"}'
if [ "$HTTP_STATUS" = "422" ] || [ "$(json_status)" = "false" ]; then
    test_pass "Update dashboard configuration item (missing fields rejected)"
else
    test_fail "Update dashboard configuration item (missing fields rejected)" \
        "expected 422 or status=false ($(_ctx))"
fi

# ── Dashboard API keys ───────────────────────────────────────────────────────
# The API-keys feature is gated by the Server/dashboard_api_key flag (default
# off).  Test ordering matters: enable the feature FIRST, then the full CRUD
# (list → create → delete) actually exercises the real code path with strict
# status=true assertions instead of the "feature disabled" short-circuit.  We
# restore the flag at the end so suite ordering stays side-effect free.
api POST "/api/updateDashboardConfigurationItem" \
    '{"section":"Server","key":"dashboard_api_key","value":"true"}'
assert_ok "Enable dashboard API keys feature"

api GET "/api/getDashboardAPIKeys"
assert_ok "Get dashboard API keys"

# Create a key.  The new key value is returned in `message`; its KeyId is the
# first 8 characters (see newDashboardAPIKey), which `deleteDashboardAPIKey`
# matches on.
new_key_id=""
api POST "/api/newDashboardAPIKey" '{"neverExpire":true}'
if assert_ok "Create new dashboard API key"; then
    new_key_value=$(json_field "message")
    new_key_id="${new_key_value:0:8}"
fi

if [ -n "$new_key_id" ]; then
    api POST "/api/deleteDashboardAPIKey" "{\"Key\":\"${new_key_id}\"}"
    assert_ok "Delete dashboard API key"
else
    test_fail "Delete dashboard API key" "could not resolve created key id ($(_ctx))"
fi

# Restore the feature flag to its default (off).
api POST "/api/updateDashboardConfigurationItem" \
    '{"section":"Server","key":"dashboard_api_key","value":"false"}'
assert_ok "Restore dashboard API keys feature to default"

# ── Locale ───────────────────────────────────────────────────────────────────
api GET "/api/locale"
assert_ok "Get locale"

# ── Changelog ────────────────────────────────────────────────────────────────
api GET "/api/getCurrentVersionChangelog?version=flat-bridge-v1.5.0"
assert_ok "Get current version changelog"

api GET "/api/getCurrentVersionChangelog"
assert_http "Get current version changelog (missing version rejected)" "422"

finish_suite "System Status and Dashboard API"
exit $?
