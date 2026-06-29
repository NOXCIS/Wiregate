#!/bin/bash
# CPS Pattern API tests (jq-free, logged, strict)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "cps"

echo "=========================================="
echo "CPS Pattern API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Built-in patterns (must exist) ───────────────────────────────────────────
for proto in quic http_get dns; do
    api GET "/api/cps-patterns/${proto}"
    if assert_ok "Get CPS pattern (${proto})"; then
        assert_field_present "CPS pattern (${proto}) includes data" "data"
    fi
done

# ── Optional patterns (may be unconfigured — endpoint must still respond) ────
for proto in json http_response; do
    api GET "/api/cps-patterns/${proto}"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        test_pass "Get CPS pattern (${proto})"
    elif [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "false" ] \
         && { body_contains "not found" || body_contains "no pattern" || body_contains "No pattern"; }; then
        test_pass "Get CPS pattern (${proto}) (not configured — endpoint works)"
    else
        test_fail "Get CPS pattern (${proto})" "unexpected response ($(_ctx))"
    fi
done

# ── Statistics ───────────────────────────────────────────────────────────────
api GET "/api/cps-patterns/statistics"
if assert_ok "Get CPS patterns statistics"; then
    assert_field_present "CPS statistics include data" "data"
fi

# ── Add a custom pattern ─────────────────────────────────────────────────────
test_pattern="<b 0xc0><c><t><r 16>"
pattern_id=""
api POST "/api/cps-patterns" \
    "{\"protocol\":\"http_get\",\"cps_pattern\":\"$(printf '%s' "$test_pattern" | sed 's/"/\\"/g')\"}"
if assert_ok "Add CPS pattern"; then
    pattern_id=$(json_field "id")
fi

# ── Reject add with missing fields ───────────────────────────────────────────
api POST "/api/cps-patterns" '{"protocol":"http_get"}'
if [ "$HTTP_STATUS" = "422" ] || [ "$(json_status)" = "false" ]; then
    test_pass "Add CPS pattern (missing fields rejected)"
else
    test_fail "Add CPS pattern (missing fields rejected)" "expected 422/status=false ($(_ctx))"
fi

# ── Delete the pattern we added ──────────────────────────────────────────────
if [ -z "$pattern_id" ]; then
    # The add response did not carry the id; fall back to the most recent
    # pattern id for the protocol (the one we just added).
    api GET "/api/cps-patterns/http_get/all"
    pattern_id=$(json_field_last "id")
fi

if [ -n "$pattern_id" ]; then
    api DELETE "/api/cps-patterns/${pattern_id}"
    assert_ok "Delete CPS pattern"
else
    test_skip "Delete CPS pattern" "could not resolve pattern id to delete"
fi

finish_suite "CPS Pattern API"
exit $?
