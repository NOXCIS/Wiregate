#!/bin/bash
# =============================================================================
# Canonical WireGate API test entrypoint
# =============================================================================
#
# Fully hermetic: this runner OWNS the WireGate container lifecycle.  It boots a
# fresh ephemeral WireGate instance (+ Redis) from the test image, waits for
# /api/health, runs every scripts/tests/test_*.sh suite against it, aggregates
# results from the per-suite JSON reports, then tears the container down.
#
# This removes the previous "run against whatever happens to be on localhost"
# footgun — every run starts from a known-good, freshly-booted instance.
#
# Usage:
#   scripts/tests/run_all_tests.sh
#
# Environment:
#   KEEP_CONTAINERS=1   Leave the WireGate container running after the run
#   NO_LIFECYCLE=1      Do NOT manage the container; run against TEST_APP_URL
#                       as-is (for iterating against an already-running instance)
#   WG_TEST_PORT        Host/container port for the ephemeral instance (16060)
#   WG_TEST_IMAGE       WireGate test image (wiregate-test-deps:latest)
#   TEST_USERNAME / TEST_PASSWORD   Dashboard credentials (admin / admin)
#   TEST_INFRA          Start real infra sidecars (Mailpit + OpenLDAP) and run
#                       the Tier-3 infra suite against them (default: 1).
#                       Set TEST_INFRA=0 to skip the sidecars and leave the
#                       Tier-3 real-infra groups skipped.  SPOOF_INFRA is still
#                       honoured as a deprecated alias.
#   RUN_EMAIL_TESTS / RUN_TOR_TESTS / RUN_WEIR_TESTS / ...  passed to test_infra
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT_DIR"

# Shared session/log locations for the whole run.
export COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_run_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_run_csrf_token.txt}"

# Start real infrastructure sidecars (Mailpit + OpenLDAP) for the Tier-3 infra
# suite by default so a full run exercises those endpoints for real.  Accept the
# deprecated SPOOF_INFRA name as an alias.
export TEST_INFRA="${TEST_INFRA:-${SPOOF_INFRA:-1}}"
export SPOOF_INFRA="$TEST_INFRA"

source "$SCRIPT_DIR/../test_helpers.sh"

NO_LIFECYCLE="${NO_LIFECYCLE:-0}"

cleanup() {
    if [ "$NO_LIFECYCLE" != "1" ]; then
        wiregate_down
    elif [ "$TEST_INFRA" = "1" ] && [ "${KEEP_CONTAINERS:-0}" != "1" ]; then
        # In NO_LIFECYCLE mode wiregate_down is skipped, but the runner still
        # started the sidecars, so tear them down here.
        test_sidecars_down
    fi
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}
trap cleanup EXIT

echo "=========================================="
echo "WireGate API Test Run"
echo "=========================================="

# ── Bring up the hermetic environment ───────────────────────────────────────
if [ "$NO_LIFECYCLE" != "1" ]; then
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
else
    echo "NO_LIFECYCLE=1 — using existing instance at ${TEST_APP_URL}"
    if ! wiregate_wait_healthy 30; then
        echo -e "${RED}No healthy WireGate at ${TEST_APP_URL}.${NC}" >&2
        exit 1
    fi
fi

# ── Start real infrastructure sidecars (Mailpit + OpenLDAP) ──────────────────
if [ "$TEST_INFRA" = "1" ]; then
    echo ""
    echo "Starting test infrastructure sidecars (Mailpit + OpenLDAP)..."
    if ! test_sidecars_up; then
        echo -e "${RED}Aborting: infrastructure sidecars never became ready.${NC}" >&2
        echo "Run with TEST_INFRA=0 to skip the Tier-3 real-infra groups." >&2
        exit 1
    fi
    echo "Sidecars ready."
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
echo "=========================================="

[ $FAILED -eq 0 ] && [ ${#FAILED_SUITES[@]} -eq 0 ]
