#!/bin/bash
# macOS ships bash 3.2, which lacks BASHPID (used by parallel-safe test
# helpers). Re-exec under a modern bash when one is available.
if [ "${BASH_VERSINFO[0]:-0}" -lt 4 ]; then
    for modern_bash in /opt/homebrew/bin/bash /usr/local/bin/bash; do
        if [ -x "$modern_bash" ]; then
            exec "$modern_bash" "$0" "$@"
        fi
    done
fi
# =============================================================================
# Targeted test runner — one suite (or group) against the live compose stack
# =============================================================================
#
# Runs the same scripts/tests/test_*.sh suites as run_all_tests.sh but only
# the ones you name (or a named group), so a bug fix can be validated in
# minutes against a live stack instead of a full two-mode API matrix.
#
# Usage:
#   bash scripts/tests/run_suite.sh <suite> [suite...]
#   bash scripts/tests/run_suite.sh --group <smoke|api|hammer|stress|cloudflare>
#   bash scripts/tests/run_suite.sh --list
#
# Suite names are normalized (peer_jobs → scripts/tests/test_peer_jobs.sh,
# test_peer_jobs also accepted); repo-root-relative paths pass through as-is
# (e.g. scripts/integration_test.sh for the standalone integration smoke).
#
# Environment:
#   NO_LIFECYCLE=1     Reuse the running stack at TEST_APP_URL (no bring-up)
#   WG_RECREATE=1      Force-recreate the wiregate container before running
#   WG_DASHBOARD_TYPE  simple|scale — dashboard mode (implies a recreate so
#                      the stack actually runs that mode)
#   WG_TEST_PORT, TEST_USERNAME / TEST_PASSWORD   as in run_all_tests.sh
#
# Out of scope — special stacks, run via their own scripts:
#   bash .gitlab/ci/run-ratelimit.sh   (auth-bruteforce 429 suite)
#   bash scripts/tests/test_pentest.sh  (pentest tooling stack)
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT_DIR"

# Same session/log locations as the canonical runner, so auth is shared.
export COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_run_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_run_csrf_token.txt}"

source "$SCRIPT_DIR/_suite_registry.sh"
source "scripts/test_helpers.sh"

NO_LIFECYCLE="${NO_LIFECYCLE:-0}"
WG_RECREATE="${WG_RECREATE:-0}"

usage() {
    echo "Usage: bash scripts/tests/run_suite.sh <suite> [suite...]" >&2
    echo "       bash scripts/tests/run_suite.sh --group <smoke|api|hammer|stress|cloudflare>" >&2
    echo "       bash scripts/tests/run_suite.sh --list" >&2
    echo "" >&2
    echo "  NO_LIFECYCLE=1  reuse the running stack   WG_RECREATE=1  force-recreate wiregate" >&2
}

# resolve_suites OUT [names...] — normalize suite names into script paths.
resolve_suites() {
    local -n _out="$1"
    shift
    local name script
    for name in "$@"; do
        case "$name" in
            */*) script="$name" ;;                          # explicit path
            *)   script="scripts/tests/test_${name#test_}.sh" ;;
        esac
        if [ ! -e "$script" ]; then
            echo "ERROR: unknown suite '$name' (no $script)" >&2
            return 1
        fi
        _out+=("$script")
    done
}

# expand_group OUT NAME — resolve a registry group into script paths.
expand_group() {
    local -n _out="$1"
    local group="$2" names="" s
    if [ "$group" = "api" ]; then
        # Derived so group membership can never drift from the canonical order.
        for s in "${ORDERED_SUITES[@]}"; do
            case "$s" in test_async_load|test_parallel_hammer) continue ;; esac
            names="$names $s"
        done
    else
        names="${SUITE_GROUPS[$group]:-}"
    fi
    if [ -z "$names" ]; then
        echo "ERROR: unknown group '$group' (known: smoke api hammer stress cloudflare)" >&2
        return 1
    fi
    # Pass "$1" (the caller's array name), NOT the nameref — handing a nameref
    # its own name creates a circular reference and silently drops results.
    # shellcheck disable=SC2086 -- intentional word-splitting into names.
    resolve_suites "$1" $names
}

# ensure_stack — bring the stack up (or reuse/recreate it), then authenticate
# once so all suites share the session.
ensure_stack() {
    local mode="${WG_DASHBOARD_TYPE:-${DASHBOARD_TYPE:-}}"
    if [ "$NO_LIFECYCLE" = "1" ]; then
        echo "NO_LIFECYCLE=1 — reusing the running stack at ${TEST_APP_URL}"
        if ! compose_wait_healthy 20; then
            echo -e "${RED}No healthy WireGate at ${TEST_APP_URL} (NO_LIFECYCLE=1).${NC}" >&2
            exit 1
        fi
    elif [ "$WG_RECREATE" = "1" ] || [ -n "$mode" ]; then
        echo "=== Ensuring WireGate with DASHBOARD_TYPE=${mode:-simple} (recreate) ==="
        compose_recreate_wiregate
        compose_ensure_test_sidecars
        if ! compose_wait_healthy "$(compose_health_wait_seconds "$mode")"; then
            echo -e "${RED}WireGate never became healthy.${NC}" >&2
            exit 1
        fi
    elif compose_wait_healthy 10; then
        echo "Stack already healthy at ${TEST_APP_URL} — running as-is."
    else
        echo "=== Bringing up the live WireGate stack (docker compose) ==="
        compose_up
        if ! compose_wait_healthy "$(compose_health_wait_seconds)"; then
            echo -e "${RED}WireGate never became healthy.${NC}" >&2
            exit 1
        fi
    fi

    echo ""
    echo "Authenticating..."
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
    if ! authenticate; then
        echo -e "${RED}Authentication failed — aborting.${NC}" >&2
        exit 1
    fi
    echo "Authenticated; session shared across suites."
    echo ""
}

# ── Argument parsing ────────────────────────────────────────────────────────
SELECTED=()
case "${1:-}" in
    --list)
        echo "Suites (canonical order):"
        for s in "${ORDERED_SUITES[@]}"; do
            echo "  $s"
        done
        echo ""
        echo "Groups:"
        echo "  smoke      — integration smoke + auth + welcome + system"
        echo "  api        — ORDERED_SUITES minus test_async_load/test_parallel_hammer"
        echo "  hammer     — test_async_load + test_parallel_hammer"
        echo "  stress     — test_stress + test_mesh_stress"
        echo "  cloudflare — test_cloudflare_tunnel (needs WG_CF_E2E=1 + CF_* credentials)"
        exit 0
        ;;
    --group)
        [ -n "${2:-}" ] || { usage; exit 2; }
        expand_group SELECTED "$2" || exit 2
        ;;
    -h|--help)
        usage
        exit 0
        ;;
    "")
        usage
        exit 2
        ;;
    *)
        resolve_suites SELECTED "$@" || exit 2
        ;;
esac

if [ "${#SELECTED[@]}" -eq 0 ]; then
    echo "ERROR: nothing to run" >&2
    exit 2
fi

echo "=========================================="
echo "WireGate targeted test run"
echo "=========================================="
echo "Target:   ${TEST_APP_URL}"
echo "Mode:     ${WG_DASHBOARD_TYPE:-${DASHBOARD_TYPE:-<default>}}"
echo "Suites:   ${SELECTED[*]}"
echo ""

ensure_stack

# ── Run each selected suite with NO_LIFECYCLE=1 (stack already managed) ─────
FAILED=0
for script in "${SELECTED[@]}"; do
    suite="${script##*/}"
    suite="${suite%.sh}"
    echo "=========================================="
    echo "Running ${suite} (${script})"
    echo "=========================================="
    env NO_LIFECYCLE=1 "$BASH" "$script"
    rc=$?
    if [ "$rc" -ne 0 ]; then
        FAILED=1
        echo -e "${RED}Suite ${suite} failed (exit ${rc})${NC}" >&2
    fi
    echo ""
done

# ── CI reproduction block ───────────────────────────────────────────────────
echo "=========================================="
echo "CI reproduction"
echo "=========================================="
printf '  env NO_LIFECYCLE=%s WG_RECREATE=%s WG_DASHBOARD_TYPE=%s bash scripts/tests/run_suite.sh %s\n' \
    "$NO_LIFECYCLE" "$WG_RECREATE" "${WG_DASHBOARD_TYPE:-}" "${SELECTED[*]}"
echo "  Artifacts: ${WG_TEST_RESULTS_DIR}/api-tests-<suite>.json"
echo "             ${WG_TEST_RESULTS_DIR}/logs/<suite>.log"
if [[ " ${SELECTED[*]} " == *"scripts/tests/test_parallel_hammer.sh"* ]] && [ "${WG_DASHBOARD_TYPE:-}" = "scale" ]; then
    echo "  Note: run_all_tests.sh recreates wiregate before test_parallel_hammer in"
    echo "        scale mode for stability — use it (WG_SUITES filter) if hammer flakes."
fi
echo "=========================================="
echo ""

[ "$FAILED" -eq 0 ]
