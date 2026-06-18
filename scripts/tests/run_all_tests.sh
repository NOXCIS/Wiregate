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

# ── Suite bookkeeping + runner helper ────────────────────────────────────────
mkdir -p "$ROOT_DIR/test-results"
FAILED_SUITES=()
RAN_SUITES=()

# run_suite NAME — run scripts/tests/NAME.sh, record it in RAN_SUITES, and add
# it to FAILED_SUITES on a non-zero exit.  Suites print their own summary.
run_suite() {
    local suite="$1" test_script
    test_script="$SCRIPT_DIR/${suite}.sh"
    [ -e "$test_script" ] || { echo "WARNING: $test_script not found, skipping"; return; }
    echo "=========================================="
    echo "Running $suite"
    echo "=========================================="
    bash "$test_script"
    local rc=$?
    RAN_SUITES+=("$suite")
    if [ "$rc" -ne 0 ]; then
        FAILED_SUITES+=("$suite")
    fi
    echo ""
}

# ── Standalone unit suites (no live stack needed) ────────────────────────────
# The Rust workspace (cargo test) and the frontend Vitest run are self-contained
# — they need no Docker stack, so they run first and still execute even if the
# stack later fails to come up.  Each self-skips when its toolchain is absent.
# Set WG_SKIP_UNIT=1 to skip them (e.g. when iterating only on the API suites).
if [ "${WG_SKIP_UNIT:-0}" != "1" ]; then
    echo "=========================================="
    echo "Standalone unit suites (Rust + frontend)"
    echo "=========================================="
    echo ""
    run_suite "test_rust"
    run_suite "test_frontend"
else
    echo "WG_SKIP_UNIT=1 — skipping Rust + frontend unit suites."
    echo ""
fi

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

# ── Run each API suite in dependency order ───────────────────────────────────
# Phase 1: read-only / authentication (no shared-state mutation)
# Phase 2: self-contained suites (create + cleanup their own configs)
# Phase 3: config-mutating but self-contained (each creates its own config)
# Phase 4: dashboard / system mutators (run last)
ORDERED_SUITES=(
    # Phase 1 — read-only
    "test_auth"
    "test_welcome"
    # Phase 2 — self-contained with own configs
    "test_backups"
    "test_rate_limit"
    "test_mesh"
    "test_cps"
    "test_iptables_scripts"
    # Phase 3 — config-mutating but self-contained
    "test_configs"
    "test_peers"
    "test_peer_jobs"
    "test_peer_jobs_exec"
    "test_awg"
    "test_misc"
    "test_observability"
    "test_sse"
    # Phase 4 — dashboard/system mutators
    "test_system"
    "test_infra"
)

for suite in "${ORDERED_SUITES[@]}"; do
    run_suite "$suite"
done

# Phase 5 — heavy stress/load (opt-in; hammers the server, so it runs last).
if [ "${WG_RUN_STRESS:-0}" = "1" ]; then
    run_suite "test_stress"
else
    echo "WG_RUN_STRESS!=1 — skipping stress suite (set WG_RUN_STRESS=1 to enable)."
    echo ""
fi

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
