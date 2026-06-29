#!/bin/bash
# Welcome Flow & Rate-Limit Reset API tests (jq-free, logged, strict)
#
# SAFETY NOTE: Welcome_Finish is exercised only with credentials that WILL FAIL
# validation (too short / mismatched), so it can never accidentally change the
# system password even when welcome_session is active.
#
# Welcome_Finish behaves differently depending on welcome_session state:
#   • welcome_session ACTIVE   — the endpoint validates the supplied password
#     and returns status=false for an invalid/mismatched one (real rejection).
#   • welcome_session INACTIVE — setup is already complete, so the endpoint is
#     a no-op that never inspects the password and returns status=true.
# We detect the state up-front via Welcome_GetTotpLink (which reports
# status=true only while welcome_session is active) and assert the correct
# behaviour for whichever state the live instance is in.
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
# Welcome_GetTotpLink returns status=true only while welcome_session is active,
# and status=false ("Setup already completed") once setup is done.  Use it to
# decide which Welcome_Finish behaviour to assert below.
api GET "/api/Welcome_GetTotpLink"
assert_well_formed "Welcome_GetTotpLink"
WELCOME_ACTIVE=0
[ "$(json_status)" = "true" ] && WELCOME_ACTIVE=1
echo "welcome_session active: $([ "$WELCOME_ACTIVE" = "1" ] && echo yes || echo no)"

api POST "/api/Welcome_VerifyTotpLink" '{"totp":"123456"}'
assert_well_formed "Welcome_VerifyTotpLink"

api POST "/api/Reset_MFA" '{}'
assert_well_formed "Reset_MFA"

# Invalid password (too short).  When welcome is active this MUST be rejected
# (status=false); when setup is already complete the endpoint is a no-op that
# returns status=true without ever touching the password.
api POST "/api/Welcome_Finish" '{"username":"admin","newPassword":"short","repeatNewPassword":"short"}'
if [ "$WELCOME_ACTIVE" = "1" ]; then
    assert_status_false "Welcome_Finish rejects invalid password (welcome active)"
else
    assert_ok "Welcome_Finish no-op when setup already completed (invalid password)"
fi

# Mismatched passwords — same state-dependent expectation.
api POST "/api/Welcome_Finish" '{"username":"admin","newPassword":"SafePass1!","repeatNewPassword":"SafePass2!"}'
if [ "$WELCOME_ACTIVE" = "1" ]; then
    assert_status_false "Welcome_Finish rejects mismatched passwords (welcome active)"
else
    assert_ok "Welcome_Finish no-op when setup already completed (mismatched passwords)"
fi

# ── Reset rate limit ─────────────────────────────────────────────────────────
api POST "/api/reset-rate-limit" '{"identifier":"127.0.0.1"}'
assert_well_formed "Reset rate limit"

api POST "/api/reset-rate-limit" '{}'
assert_well_formed "Reset rate limit (missing identifier)"

finish_suite "Welcome Flow & Rate-Limit Reset API"
exit $?
