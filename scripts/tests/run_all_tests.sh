#!/bin/bash
# =============================================================================
# Canonical WireGate API test entrypoint — runs against the LIVE compose stack
# =============================================================================

# macOS ships bash 3.2, which lacks BASHPID (used by parallel-safe test
# helpers).  Re-exec under a modern bash when one is available so suites and
# helpers run consistently.
if [ "${BASH_VERSINFO[0]:-0}" -lt 4 ]; then
    for modern_bash in /opt/homebrew/bin/bash /usr/local/bin/bash; do
        if [ -x "$modern_bash" ]; then
            exec "$modern_bash" "$0" "$@"
        fi
    done
fi
#
# Brings up the real docker-compose stack (production docker-compose.yml +
# docker-compose.test.yml overlay with the Mailpit/OpenLDAP/client sidecars),
# waits for the live `wiregate` dashboard to report healthy on :6060, then runs
# every scripts/tests/test_*.sh suite against it and aggregates the per-suite
# JSON reports.
#
# By default the API suites run TWICE — once with DASHBOARD_TYPE=simple (SQLite)
# and once with DASHBOARD_TYPE=scale (PostgreSQL + Redis).  Each mode is a
# separate stack recreate + full suite pass; results land under
# test-results/simple/ and test-results/scale/.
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
#   WG_DASHBOARD_TYPE    Run API suites for one mode only (simple or scale)
#   WG_DASHBOARD_MODES  Space-separated modes to run (default: "simple scale")
#   DASHBOARD_TYPE      Passed through to docker compose for the wiregate service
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

# Which dashboard modes to exercise.  Default: both simple and scale, separately.
resolve_dashboard_modes() {
    local -n _out="$1"
    # WG_DASHBOARD_MODES (space-separated list, set by CI scripts) takes
    # priority over WG_DASHBOARD_TYPE (single-mode override, may be
    # auto-derived from .env's DASHBOARD_TYPE).  This ensures an explicit
    # "simple scale" from the CI runner actually runs both modes instead of
    # being silently overridden by .env's DASHBOARD_TYPE=simple.
    if [ -n "${WG_DASHBOARD_MODES:-}" ]; then
        read -r -a _out <<< "$WG_DASHBOARD_MODES"
    elif [ -n "${WG_DASHBOARD_TYPE:-}" ]; then
        _out=("$WG_DASHBOARD_TYPE")
    elif [ "$NO_LIFECYCLE" = "1" ]; then
        _out=("${DASHBOARD_TYPE:-simple}")
    else
        _out=(simple scale)
    fi
}

DASHBOARD_MODES=()
resolve_dashboard_modes DASHBOARD_MODES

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
echo "Modes:    ${DASHBOARD_MODES[*]}"
echo "Infra:    TEST_INFRA=${TEST_INFRA}"
echo "Teardown: $([ "$WG_TEARDOWN" = "1" ] && echo "yes (WG_TEARDOWN=1)" || echo "no — stack left running")"
echo ""

# ── Suite bookkeeping + runner helper ────────────────────────────────────────
mkdir -p "$ROOT_DIR/test-results"
UNIT_FAILED_SUITES=()
UNIT_RAN_SUITES=()
FAILED_MODES=()

# run_suite NAME — run scripts/tests/NAME.sh, record it in the caller's suite
# arrays, and add it to the failed list on a non-zero exit.
run_suite() {
    local suite="$1"
    shift
    local -n _ran="$1"
    local -n _failed="$2"
    local test_script
    test_script="$SCRIPT_DIR/${suite}.sh"
    [ -e "$test_script" ] || { echo "WARNING: $test_script not found, skipping"; return; }
    echo "=========================================="
    echo "Running $suite"
    echo "=========================================="
    env NO_LIFECYCLE=1 "$BASH" "$test_script"
    local rc=$?
    _ran+=("$suite")
    if [ "$rc" -ne 0 ]; then
        _failed+=("$suite")
    fi
    echo ""
}

# aggregate_reports RESULTS_DIR RAN_SUITES — sum passed/failed/skipped from JSON.
aggregate_reports() {
    local results_dir="$1"
    shift
    local -a suites=("$@")
    local suite report p f s
    AGG_TOTAL=0; AGG_PASSED=0; AGG_FAILED=0; AGG_SKIPPED=0
    for suite in "${suites[@]}"; do
        report="$results_dir/api-tests-${suite#test_}.json"
        [ -f "$report" ] || report="$results_dir/api-tests-${suite}.json"
        [ -f "$report" ] || continue
        p=$(grep -Eo '"passed"[[:space:]]*:[[:space:]]*[0-9]+'  "$report" | grep -Eo '[0-9]+$' | head -1); p=${p:-0}
        f=$(grep -Eo '"failed"[[:space:]]*:[[:space:]]*[0-9]+'  "$report" | grep -Eo '[0-9]+$' | head -1); f=${f:-0}
        s=$(grep -Eo '"skipped"[[:space:]]*:[[:space:]]*[0-9]+' "$report" | grep -Eo '[0-9]+$' | head -1); s=${s:-0}
        AGG_PASSED=$((AGG_PASSED + p)); AGG_FAILED=$((AGG_FAILED + f)); AGG_SKIPPED=$((AGG_SKIPPED + s))
        AGG_TOTAL=$((AGG_TOTAL + p + f + s))
    done
}

print_mode_summary() {
    local mode="$1" results_dir="$2"
    shift 2
    local -a failed_suites=("$@")
    echo "=========================================="
    echo "Mode Summary: DASHBOARD_TYPE=${mode}"
    echo "=========================================="
    echo "Total:   $AGG_TOTAL"
    echo -e "${GREEN}Passed:  $AGG_PASSED${NC}"
    echo -e "${RED}Failed:  $AGG_FAILED${NC}"
    echo -e "${YELLOW}Skipped: $AGG_SKIPPED${NC}"
    if [ ${#failed_suites[@]} -gt 0 ]; then
        echo ""
        echo "Suites with failures:"
        local s
        for s in "${failed_suites[@]}"; do
            echo "  - $s"
        done
    fi
    echo "Reports: ${results_dir}/"
    echo "Logs:    ${results_dir}/logs/"
    echo "=========================================="
    echo ""
}

# Parsed with the other helpers at startup — not reread from the script tail
# after multi-hour runs (avoids spurious "unexpected token `('" on echo lines).
print_grand_summary() {
    local last_mode=""
    if [ ${#DASHBOARD_MODES[@]} -gt 0 ]; then
        last_mode="${DASHBOARD_MODES[${#DASHBOARD_MODES[@]}-1]}"
    fi

    echo "=========================================="
    echo 'Overall Test Summary (all modes)'
    echo "=========================================="
    echo "Modes:   ${DASHBOARD_MODES[*]}"
    echo "Total:   $GRAND_TOTAL"
    echo -e "${GREEN}Passed:  $GRAND_PASSED${NC}"
    echo -e "${RED}Failed:  $GRAND_FAILED${NC}"
    echo -e "${YELLOW}Skipped: $GRAND_SKIPPED${NC}"
    if [ ${#UNIT_FAILED_SUITES[@]} -gt 0 ]; then
        echo ""
        echo "Unit suites with failures:"
        local s
        for s in "${UNIT_FAILED_SUITES[@]}"; do
            echo "  - $s"
        done
    fi
    if [ ${#FAILED_MODES[@]} -gt 0 ]; then
        echo ""
        echo "Dashboard modes with failures:"
        local m
        for m in "${FAILED_MODES[@]}"; do
            echo "  - $m"
        done
    fi
    echo ""
    echo "Per-mode results:"
    local mode
    for mode in "${DASHBOARD_MODES[@]}"; do
        echo "  - test-results/${mode}/"
    done
    echo "Unit results: test-results/"
    if [ "$NO_LIFECYCLE" != "1" ] && [ "$WG_TEARDOWN" != "1" ]; then
        echo ""
        if [ -n "$last_mode" ]; then
            echo "Stack left running (last mode: ${last_mode}). Tear down with:"
        else
            echo "Stack left running. Tear down with:"
        fi
        echo "  docker compose -f docker-compose.yml -f docker-compose.test.yml down -v"
    fi
    echo "=========================================="
}

# ── Standalone unit suites (no live stack; not mode-specific) ────────────────
unset WG_DASHBOARD_TYPE DASHBOARD_TYPE
export WG_TEST_RESULTS_DIR="$ROOT_DIR/test-results"

if [ "${WG_SKIP_UNIT:-0}" != "1" ]; then
    echo "=========================================="
    echo "Standalone unit suites (Rust + frontend)"
    echo "=========================================="
    echo ""
    run_suite "test_rust" UNIT_RAN_SUITES UNIT_FAILED_SUITES
    run_suite "test_frontend" UNIT_RAN_SUITES UNIT_FAILED_SUITES
else
    echo "WG_SKIP_UNIT=1 — skipping Rust + frontend unit suites."
    echo ""
fi

# API suites run in dependency order within each dashboard mode.  The order is
# defined once in the shared registry so run_all_tests.sh and the targeted
# run_suite.sh can never drift.
source "$SCRIPT_DIR/_suite_registry.sh"

# WG_SUITES (space-separated, bare or test_-prefixed names) filters the API
# matrix to a subset before the mode loop — validate a fix in minutes without
# the full pass:
#   WG_SUITES="test_peer_jobs test_rate_limit" WG_DASHBOARD_MODES=simple \
#     WG_SKIP_UNIT=1 bash scripts/tests/run_all_tests.sh
if [ -n "${WG_SUITES:-}" ]; then
    read -r -a _wg_wanted <<< "$WG_SUITES"
    _wg_filtered=()
    for _wg_s in "${ORDERED_SUITES[@]}"; do
        for _wg_w in "${_wg_wanted[@]}"; do
            if [ "$_wg_w" = "$_wg_s" ] || [ "test_${_wg_w}" = "$_wg_s" ]; then
                _wg_filtered+=("$_wg_s")
                break
            fi
        done
    done
    ORDERED_SUITES=("${_wg_filtered[@]}")
    echo "WG_SUITES filter: running ${ORDERED_SUITES[*]:-<none matched>}"
    if [ "${#ORDERED_SUITES[@]}" -eq 0 ]; then
        echo -e "${RED}No WG_SUITES entries matched any suite (${WG_SUITES}).${NC}" >&2
        exit 1
    fi
fi

# run_mode_pass MODE — bring up/recreate stack for MODE and run API suites.
run_mode_pass() {
    local mode="$1"
    local mode_idx="${2:-0}"
    local -a mode_ran=() mode_failed=()
    local results_dir="$ROOT_DIR/test-results/$mode"

    export WG_DASHBOARD_TYPE="$mode"
    export DASHBOARD_TYPE="$mode"
    export WG_TEST_RESULTS_DIR="$results_dir"
    mkdir -p "$WG_TEST_RESULTS_DIR/logs"

    echo ""
    echo "##########################################"
    echo "# DASHBOARD_TYPE=${mode}"
    echo "# Results: ${results_dir}/"
    echo "##########################################"
    echo ""

    if [ "$NO_LIFECYCLE" != "1" ]; then
        if [ "$mode_idx" -eq 0 ]; then
            if [ "$TEST_INFRA" = "1" ]; then
                compose_up
            else
                compose_up redis postgres wiregate dashboard-proxy test-client
            fi
        else
            compose_recreate_wiregate
            compose_ensure_test_sidecars
        fi
        if ! compose_wait_healthy "$(compose_health_wait_seconds "$mode")"; then
            echo -e "${RED}Aborting: WireGate (${mode}) never became healthy.${NC}" >&2
            FAILED_MODES+=("$mode")
            return 1
        fi
        if [ "$TEST_INFRA" = "1" ] && [ "$mode_idx" -eq 0 ]; then
            compose_wait_service_healthy "$WG_TEST_MAILPIT" 60 || \
                echo -e "${YELLOW}Mailpit not healthy — email group may skip.${NC}" >&2
            compose_wait_service_healthy "$WG_TEST_LDAP" 90 || \
                echo -e "${YELLOW}OpenLDAP not healthy — LDAP group may skip.${NC}" >&2
        fi
    else
        echo "NO_LIFECYCLE=1 — using existing instance at ${TEST_APP_URL}"
        if ! compose_wait_healthy "$(compose_health_wait_seconds "$mode")"; then
            echo -e "${RED}No healthy WireGate at ${TEST_APP_URL}.${NC}" >&2
            FAILED_MODES+=("$mode")
            return 1
        fi
    fi

    echo ""
    echo "Authenticating for DASHBOARD_TYPE=${mode}..."
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
    if ! authenticate; then
        echo -e "${RED}Authentication failed (${mode}) — skipping API suites.${NC}" >&2
        FAILED_MODES+=("$mode")
        return 1
    fi
    echo "Authenticated; session shared across suites for this mode."
    echo ""

    local suite
    for suite in "${ORDERED_SUITES[@]}"; do
        # Scale + async_load can leave uvicorn/socat wedged; a wiregate-only
        # recreate before the parallel hammer resets the pool and sidecars so
        # 13 concurrent suites do not immediately collapse the live API
        # (CI signature: post-hammer HTTP 000 / "server may be crashed").
        if [ "$suite" = "test_parallel_hammer" ] && [ "$mode" = "scale" ]; then
            echo "Scale mode: recreating WireGate before parallel hammer (async_load recovery)..."
            compose_recreate_wiregate
            compose_ensure_test_sidecars
            if ! compose_wait_healthy "$(compose_health_wait_seconds scale)"; then
                echo -e "${RED}WireGate unhealthy after pre-hammer recreate (${mode}) — skipping hammer.${NC}" >&2
                mode_ran+=("test_parallel_hammer")
                mode_failed+=("test_parallel_hammer")
                continue
            fi
            rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
            if ! authenticate; then
                echo -e "${RED}Re-auth failed after pre-hammer recreate (${mode}) — skipping hammer.${NC}" >&2
                mode_ran+=("test_parallel_hammer")
                mode_failed+=("test_parallel_hammer")
                continue
            fi
            echo "Re-authenticated after pre-hammer recreate."
            echo ""
        fi
        run_suite "$suite" mode_ran mode_failed
    done

    if [ "${WG_RUN_STRESS:-0}" = "1" ]; then
        run_suite "test_stress" mode_ran mode_failed
    else
        echo "WG_RUN_STRESS!=1 — skipping stress suite (set WG_RUN_STRESS=1 to enable)."
        echo ""
    fi

    if [ "${WG_RUN_MESH_STRESS:-0}" = "1" ]; then
        # Ensure mesh node-b is healthy before running cross-node stress
        # tests.  compose_up does a best-effort wait but node-b can take
        # several minutes on the first compose bring-up.
        if [[ "${COMPOSE_PROFILES:-}" == *mesh* ]] && [ -n "${WG_NODE_B_CONTAINER:-}" ]; then
            echo "Waiting for mesh node-b (${WG_NODE_B_CONTAINER}) before mesh stress..."
            compose_wait_service_healthy "$WG_NODE_B_CONTAINER" 300 || \
                echo -e "${YELLOW}node-b not healthy — mesh cross-node tests may skip${NC}" >&2
        fi
        run_suite "test_mesh_stress" mode_ran mode_failed
    else
        echo "WG_RUN_MESH_STRESS!=1 — skipping mesh stress suite (set WG_RUN_MESH_STRESS=1 to enable)."
        echo ""
    fi

    aggregate_reports "$results_dir" "${mode_ran[@]}"
    print_mode_summary "$mode" "$results_dir" "${mode_failed[@]}"

    if [ "$AGG_FAILED" -ne 0 ] || [ ${#mode_failed[@]} -gt 0 ]; then
        FAILED_MODES+=("$mode")
        return 1
    fi
    return 0
}

# ── Run each dashboard mode as a separate pass ───────────────────────────────
GRAND_TOTAL=0; GRAND_PASSED=0; GRAND_FAILED=0; GRAND_SKIPPED=0
AGG_TOTAL=0; AGG_PASSED=0; AGG_FAILED=0; AGG_SKIPPED=0
mode_idx=0
for mode in "${DASHBOARD_MODES[@]}"; do
    case "$mode" in
        simple|scale) ;;
        *)
            echo -e "${RED}Unknown DASHBOARD_TYPE=${mode} (expected simple or scale)${NC}" >&2
            FAILED_MODES+=("$mode")
            mode_idx=$((mode_idx + 1))
            continue
            ;;
    esac
    run_mode_pass "$mode" "$mode_idx" || true
    GRAND_TOTAL=$((GRAND_TOTAL + AGG_TOTAL))
    GRAND_PASSED=$((GRAND_PASSED + AGG_PASSED))
    GRAND_FAILED=$((GRAND_FAILED + AGG_FAILED))
    GRAND_SKIPPED=$((GRAND_SKIPPED + AGG_SKIPPED))
    mode_idx=$((mode_idx + 1))
done

# Include unit-suite failures in the grand total when present.
if [ ${#UNIT_RAN_SUITES[@]} -gt 0 ]; then
    aggregate_reports "$ROOT_DIR/test-results" "${UNIT_RAN_SUITES[@]}"
    GRAND_TOTAL=$((GRAND_TOTAL + AGG_TOTAL))
    GRAND_PASSED=$((GRAND_PASSED + AGG_PASSED))
    GRAND_FAILED=$((GRAND_FAILED + AGG_FAILED))
    GRAND_SKIPPED=$((GRAND_SKIPPED + AGG_SKIPPED))
fi

print_grand_summary

[ "$GRAND_FAILED" -eq 0 ] && [ ${#UNIT_FAILED_SUITES[@]} -eq 0 ] && [ ${#FAILED_MODES[@]} -eq 0 ]
