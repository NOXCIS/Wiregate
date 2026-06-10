#!/bin/bash
# Welcome Flow & Rate-Limit Reset API tests (jq-free, logged, strict)
#
# SAFETY NOTE: Welcome_Finish is exercised only with credentials that WILL FAIL
# validation (too short / mismatched), so it can never accidentally change the
# system password even if welcome_session were active.
#
# On a fully set-up instance welcome_session is inactive, so these public
# endpoints correctly return status=false ("already completed"). We therefore
# assert the endpoint responds correctly (200 + well-formed status) rather than
# asserting a specific verdict — see assert_well_formed in test_helpers.sh.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "welcome"

echo "=========================================="
echo "Welcome Flow & Rate-Limit Reset API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Welcome flow (public; verdict is environment-dependent) ──────────────────
api GET "/api/Welcome_GetTotpLink"
assert_well_formed "Welcome_GetTotpLink"

api POST "/api/Welcome_VerifyTotpLink" '{"totp":"123456"}'
assert_well_formed "Welcome_VerifyTotpLink"

api POST "/api/Reset_MFA" '{}'
assert_well_formed "Reset_MFA"

# Invalid password (too short) — must never succeed.
api POST "/api/Welcome_Finish" '{"username":"admin","newPassword":"short","repeatNewPassword":"short"}'
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    test_fail "Welcome_Finish (invalid password rejected)" "endpoint accepted an invalid password ($(_ctx))"
else
    assert_well_formed "Welcome_Finish (invalid password rejected)"
fi

# Mismatched passwords — must never succeed.
api POST "/api/Welcome_Finish" '{"username":"admin","newPassword":"SafePass1!","repeatNewPassword":"SafePass2!"}'
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    test_fail "Welcome_Finish (mismatched passwords rejected)" "endpoint accepted mismatched passwords ($(_ctx))"
else
    assert_well_formed "Welcome_Finish (mismatched passwords rejected)"
fi

# ── Reset rate limit ─────────────────────────────────────────────────────────
api POST "/api/reset-rate-limit" '{"identifier":"127.0.0.1"}'
assert_well_formed "Reset rate limit"

api POST "/api/reset-rate-limit" '{}'
assert_well_formed "Reset rate limit (missing identifier)"

finish_suite "Welcome Flow & Rate-Limit Reset API"
exit $?
