#!/bin/bash
# Authentication API tests (jq-free, logged, strict)
#
# Note: no `set -e`.  Each assertion is independent and self-reports; we want
# every check to run and be recorded rather than aborting on the first failure.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "auth"

echo "=========================================="
echo "Authentication API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── CSRF token ───────────────────────────────────────────────────────────────
api GET "/api/csrf-token"
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    assert_field_present "Get CSRF token" "csrf_token"
else
    test_fail "Get CSRF token" "expected 200/status=true ($(_ctx))"
fi

# ── requireAuthentication ────────────────────────────────────────────────────
api GET "/api/requireAuthentication"
assert_ok "Require authentication check"

# ── validateAuthentication (authenticated) ───────────────────────────────────
api GET "/api/validateAuthentication"
if assert_ok "Validate authentication (authenticated)"; then
    assert_field_eq "Validate authentication reports data=true" "data" "true"
fi

# ── Handshake ────────────────────────────────────────────────────────────────
api GET "/api/handshake"
assert_ok "Handshake endpoint"

# ── Security check ───────────────────────────────────────────────────────────
# A security-check may legitimately report status=false (insecure config
# detected) in some environments, so we assert the endpoint responds 200 with a
# well-formed body rather than over-asserting the security verdict.
api GET "/api/security-check"
assert_well_formed "Security check endpoint"

# ── Rate-limit status ────────────────────────────────────────────────────────
api GET "/api/rate-limit-status"
if assert_ok "Get rate limit status"; then
    assert_field_present "Rate limit status includes data" "data"
fi

# ── Sign out (isolated throwaway session — must not disturb shared session) ──
test_name="Sign out invalidates session"
ORIG_COOKIE="$COOKIE_FILE"; ORIG_CSRF="$CSRF_TOKEN_FILE"
COOKIE_FILE="/tmp/wiregate_auth_throwaway_cookies.txt"
CSRF_TOKEN_FILE="/tmp/wiregate_auth_throwaway_csrf.txt"
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
if authenticate; then
    api GET "/api/signout"
    if assert_ok "Sign out"; then
        api GET "/api/validateAuthentication"
        assert_field_eq "$test_name" "data" "false"
    fi
else
    test_fail "Sign out" "could not establish throwaway session"
    test_skip "$test_name" "no throwaway session"
fi
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
COOKIE_FILE="$ORIG_COOKIE"; CSRF_TOKEN_FILE="$ORIG_CSRF"

# ── Reject invalid credentials (throwaway session) ───────────────────────────
ORIG_COOKIE="$COOKIE_FILE"; ORIG_CSRF="$CSRF_TOKEN_FILE"
COOKIE_FILE="/tmp/wiregate_auth_badcreds_cookies.txt"
CSRF_TOKEN_FILE="/tmp/wiregate_auth_badcreds_csrf.txt"
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
api POST "/api/authenticate" '{"username":"admin","password":"definitely-wrong-password"}'
assert_status_false "Authentication rejects invalid credentials"
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
COOKIE_FILE="$ORIG_COOKIE"; CSRF_TOKEN_FILE="$ORIG_CSRF"

# ── Unauthenticated validateAuthentication (no cookies) ──────────────────────
ORIG_COOKIE="$COOKIE_FILE"; ORIG_CSRF="$CSRF_TOKEN_FILE"
COOKIE_FILE="/tmp/wiregate_auth_anon_cookies.txt"
CSRF_TOKEN_FILE="/tmp/wiregate_auth_anon_csrf.txt"
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
api GET "/api/validateAuthentication"
# Public endpoint: returns 200 with status=true, data=false when not logged in.
assert_field_eq "Validate authentication (unauthenticated) reports data=false" "data" "false"
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
COOKIE_FILE="$ORIG_COOKIE"; CSRF_TOKEN_FILE="$ORIG_CSRF"

# Restore the shared session for subsequent suites.
if ! authenticate > /dev/null 2>&1; then
    echo "WARNING: failed to restore shared session after auth tests" >&2
fi

finish_suite "Authentication API"
exit $?
