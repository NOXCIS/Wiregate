#!/bin/bash
# =============================================================================
# Canonical WireGate API test entrypoint — runs against the LIVE compose stack
# =============================================================================
#
# Brings up the real docker-compose stack (production docker-compose.yml +
# docker-compose.test.yml overlay with the Mailpit/OpenLDAP/client sidecars),
# waits for the live `wiregate` dashboard to report healthy on :6060, then runs
# every scripts/tests/test_*.sh suite against it and aggregates the per-suite
# JSON reports.
#
# This replaces the old hermetic "build an ephemeral image, spawn a throwaway
# container + bespoke sidecars" footgun.  Tests now exercise the production
# image exactly as it ships, configured by .env.
#
# The stack is LEFT RUNNING after the run (so you can poke at it / re-run a
# single suite).  Tear it down explicitly with:
#   docker compose -f docker-compose.yml -f docker-compose.test.yml down -v
#
# Usage:
#   scripts/tests/run_all_tests.sh
#
# Environment:
#   NO_LIFECYCLE=1      Do NOT manage the stack; run against TEST_APP_URL as-is
#                       (for iterating against an already-running instance)
#   WG_TEARDOWN=1       Tear the whole stack down on exit instead of leaving it up
#   WG_TEST_PORT        Dashboard port (default 6060)
#   TEST_USERNAME / TEST_PASSWORD   Dashboard credentials (default: WGD_USER /
#                       WGD_PASS from .env)
#   TEST_INFRA          Run the Tier-3 infra suite against the Mailpit + OpenLDAP
#                       sidecars (default: 1).  Set TEST_INFRA=0 to skip them.
#                       SPOOF_INFRA is honoured as a deprecated alias.
#   RUN_EMAIL_TESTS / RUN_TOR_TESTS / RUN_WEIR_TESTS / ...  passed to test_infra
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT_DIR"

# Shared session/log locations for the whole run.
export COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_run_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_run_csrf_token.txt}"

# The Tier-3 infra suite runs against the compose sidecars by default.  Accept
# the deprecated SPOOF_INFRA name as an alias.
export TEST_INFRA="${TEST_INFRA:-${SPOOF_INFRA:-1}}"
export SPOOF_INFRA="$TEST_INFRA"

source "$SCRIPT_DIR/../test_helpers.sh"

NO_LIFECYCLE="${NO_LIFECYCLE:-0}"
WG_TEARDOWN="${WG_TEARDOWN:-0}"

cleanup() {
    if [ "$NO_LIFECYCLE" != "1" ] && [ "$WG_TEARDOWN" = "1" ]; then
        compose_down
    fi
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}
trap cleanup EXIT

echo "=========================================="
echo "WireGate API Test Run (live compose stack)"
echo "=========================================="
echo "Target:   ${TEST_APP_URL}"
echo "Infra:    TEST_INFRA=${TEST_INFRA}"
echo "Teardown: $([ "$WG_TEARDOWN" = "1" ] && echo "yes (WG_TEARDOWN=1)" || echo "no — stack left running")"
echo ""

# ── Bring up the live stack ──────────────────────────────────────────────────
if [ "$NO_LIFECYCLE" != "1" ]; then
    if [ "$TEST_INFRA" = "1" ]; then
        compose_up
    else
        # Skip the Mailpit/OpenLDAP sidecars; the client sidecar stays for tunnel tests.
        compose_up redis postgres wiregate test-client
    fi
    if ! compose_wait_healthy 180; then
        echo -e "${RED}Aborting: WireGate never became healthy.${NC}" >&2
        exit 1
    fi
    # Make sure the infra sidecars finished seeding before the infra suite runs,
    # so it never races their initialisation.
    if [ "$TEST_INFRA" = "1" ]; then
        compose_wait_service_healthy "$WG_TEST_MAILPIT" 60 || \
            echo -e "${YELLOW}Mailpit not healthy — email group may skip.${NC}" >&2
        compose_wait_service_healthy "$WG_TEST_LDAP" 90 || \
            echo -e "${YELLOW}OpenLDAP not healthy — LDAP group may skip.${NC}" >&2
    fi
else
    echo "NO_LIFECYCLE=1 — using existing instance at ${TEST_APP_URL}"
    if ! compose_wait_healthy 30; then
        echo -e "${RED}No healthy WireGate at ${TEST_APP_URL}.${NC}" >&2
        exit 1
    fi
fi

# ── Authenticate once; the session cookie is shared across all suites ────────
echo ""
echo "Authenticating once for the whole run..."
rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
if ! authenticate; then
    echo -e "${RED}Authentication failed — cannot run suites.${NC}" >&2
    exit 1
fi
echo "Authenticated; session shared across suites."
echo ""

# ── Run each suite ───────────────────────────────────────────────────────────
mkdir -p "$ROOT_DIR/test-results"
FAILED_SUITES=()
RAN_SUITES=()

for test_script in "$SCRIPT_DIR"/test_*.sh; do
    [ -e "$test_script" ] || continue
    suite=$(basename "$test_script" .sh)
    echo "=========================================="
    echo "Running $suite"
    echo "=========================================="

    # Suites are resilient to a non-zero exit (they print their own summary).
    bash "$test_script"
    rc=$?
    RAN_SUITES+=("$suite")
    if [ $rc -ne 0 ]; then
        FAILED_SUITES+=("$suite")
    fi
    echo ""
done

# ── Aggregate from the JSON reports (authoritative, not stdout scraping) ─────
TOTAL=0; PASSED=0; FAILED=0; SKIPPED=0
for suite in "${RAN_SUITES[@]}"; do
    report="$ROOT_DIR/test-results/api-tests-${suite#test_}.json"
    [ -f "$report" ] || report="$ROOT_DIR/test-results/api-tests-${suite}.json"
    [ -f "$report" ] || continue
    p=$(grep -Eo '"passed"[[:space:]]*:[[:space:]]*[0-9]+'  "$report" | grep -Eo '[0-9]+$'); p=${p:-0}
    f=$(grep -Eo '"failed"[[:space:]]*:[[:space:]]*[0-9]+'  "$report" | grep -Eo '[0-9]+$'); f=${f:-0}
    s=$(grep -Eo '"skipped"[[:space:]]*:[[:space:]]*[0-9]+' "$report" | grep -Eo '[0-9]+$'); s=${s:-0}
    PASSED=$((PASSED + p)); FAILED=$((FAILED + f)); SKIPPED=$((SKIPPED + s))
    TOTAL=$((TOTAL + p + f + s))
done

echo "=========================================="
echo "Overall Test Summary"
echo "=========================================="
echo "Total:   $TOTAL"
echo -e "${GREEN}Passed:  $PASSED${NC}"
echo -e "${RED}Failed:  $FAILED${NC}"
echo -e "${YELLOW}Skipped: $SKIPPED${NC}"
if [ ${#FAILED_SUITES[@]} -gt 0 ]; then
    echo ""
    echo "Suites with failures:"
    for s in "${FAILED_SUITES[@]}"; do
        echo "  - $s"
    done
fi
echo "Per-suite logs: $ROOT_DIR/test-results/logs/"
if [ "$NO_LIFECYCLE" != "1" ] && [ "$WG_TEARDOWN" != "1" ]; then
    echo ""
    echo "Stack left running. Tear down with:"
    echo "  docker compose -f docker-compose.yml -f docker-compose.test.yml down -v"
fi
echo "=========================================="

[ $FAILED -eq 0 ] && [ ${#FAILED_SUITES[@]} -eq 0 ]
