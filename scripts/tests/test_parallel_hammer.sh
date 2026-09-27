#!/bin/bash
# =============================================================================
# Parallel Cross-Suite Hammer — concurrent multi-session stress test
# =============================================================================
#
# Runs multiple isolated-config API suites simultaneously against the SAME
# live compose stack, each with its own authenticated session.  This detects
# cross-suite interference, race conditions, config-name leakage, port
# collisions, and multi-user concurrency bugs that sequential runs can't find.
#
# Type:  Parallel-concurrency test suite (new category)
# Unlike: stress (single-session hammer), async-load (read-only benchmark),
#         all other suites (sequential, single-session).
#
# Usage:
#   NO_LIFECYCLE=1 bash scripts/tests/test_parallel_hammer.sh
#   # or let the canonical runner bring the stack up:
#   bash scripts/tests/test_parallel_hammer.sh
#
# Tunables:
#   PH_PARALLEL_SUITES   Space-separated list of suite basenames to run.
#                        Default: all 11 isolated-config suites plus the 2
#                        read-only suites.
#   PH_TIMEOUT           Max wall-clock seconds per parallel runner (default 600).
#   PH_MAX_FAILURE_RATE  Tolerated failure fraction per suite (default 0.10).
#   PH_STRICT_INTERFERENCE  Require ZERO cross-contamination (default 1).
#   PH_LAUNCH_BATCH      Max runners to start per wave (default: all at once in
#                        simple mode; 4 in scale). Staggering avoids thundering
#                        the Postgres/Redis scale stack into HTTP 000.
#   PH_LAUNCH_DELAY      Seconds between launch waves (default 2).
# =============================================================================
set -uo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT_DIR="$TESTS_DIR/.."
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
cd "$ROOT_DIR"

source "$SCRIPT_DIR/test_helpers.sh"

init_suite "parallel_hammer"

# ── Tunables ─────────────────────────────────────────────────────────────────
PH_PARALLEL_SUITES="${PH_PARALLEL_SUITES:-test_backups test_peers test_peer_jobs test_peer_jobs_exec test_configs test_iptables_scripts test_misc test_observability test_sse test_mesh test_awg test_cps test_welcome}"
PH_TIMEOUT="${PH_TIMEOUT:-600}"
PH_MAX_FAILURE_RATE="${PH_MAX_FAILURE_RATE:-0.10}"
PH_STRICT_INTERFERENCE="${PH_STRICT_INTERFERENCE:-1}"
_ph_mode="${WG_DASHBOARD_TYPE:-${DASHBOARD_TYPE:-simple}}"
if [ -n "${PH_LAUNCH_BATCH:-}" ]; then
    :
elif [ "$_ph_mode" = "scale" ]; then
    PH_LAUNCH_BATCH=4
else
    PH_LAUNCH_BATCH=0   # 0 = launch all at once
fi
PH_LAUNCH_DELAY="${PH_LAUNCH_DELAY:-2}"
# Nested suite JSON must NOT overwrite sequential suite reports used by
# run_all_tests.sh aggregation (PH_MAX_FAILURE_RATE can accept a nested flake
# while still exiting 0 — overwriting peer_jobs.json previously failed the mode).
PH_NESTED_RESULTS_DIR="${WG_TEST_RESULTS_DIR}/parallel_hammer_runners"
mkdir -p "$PH_NESTED_RESULTS_DIR/logs"

# Convert to array
read -ra PH_SUITE_ARRAY <<< "$PH_PARALLEL_SUITES"

# ── Per-runner session isolation ─────────────────────────────────────────────
# Each parallel runner gets its own cookie/CSRF files under a temp directory
# so the 11+ concurrent sessions never race on the shared token file.
RUNNERS_DIR="$(mktemp -d /tmp/wg_ph_runners.XXXXXX)"
trap 'rm -rf "$RUNNERS_DIR"' EXIT

declare -A RUNNER_PIDS   # suite_name -> PID
declare -A RUNNER_EXIT   # suite_name -> exit code
declare -A RUNNER_LOG    # suite_name -> log file path

echo "=========================================="
echo "Parallel Cross-Suite Hammer"
echo "=========================================="
echo "Target:      ${TEST_APP_URL}"
echo "Mode:        ${_ph_mode}"
echo "Runners:     ${#PH_SUITE_ARRAY[@]} suites"
echo "Suites:      ${PH_PARALLEL_SUITES}"
echo "Timeout:     ${PH_TIMEOUT}s per runner"
echo "Max fail:    ${PH_MAX_FAILURE_RATE} (fraction)"
echo "Strict:      interference=${PH_STRICT_INTERFERENCE}"
if [ "$PH_LAUNCH_BATCH" -gt 0 ] 2>/dev/null; then
    echo "Launch:      batches of ${PH_LAUNCH_BATCH} (+${PH_LAUNCH_DELAY}s between waves)"
else
    echo "Launch:      all at once"
fi
echo "Nested JSON: ${PH_NESTED_RESULTS_DIR}/"
echo ""

# ── Proactive sidecar settle ─────────────────────────────────────────────────
# async_load (the suite immediately before us) hammers the dashboard-proxy
# (socat) and can leave it wedged.  Refresh sidecars now so the baseline
# health probe below starts from a clean state.
compose_ensure_test_sidecars 2>/dev/null || true
sleep 3

# ── Baseline health check ────────────────────────────────────────────────────
# The async_load suite hammers the dashboard-proxy (socat) immediately before
# this suite; allow a short recovery window before we treat HTTP 000 as fatal.
_ph_health_ok=0
for _ph_try in $(seq 1 30); do
    api GET "/api/health"
    if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
        _ph_health_ok=1
        break
    fi
    sleep 2
done
if [ "$_ph_health_ok" -eq 1 ]; then
    test_pass "Baseline health (pre-hammer)"
else
    compose_ensure_test_sidecars 2>/dev/null || true
    api GET "/api/health"
    if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
        test_pass "Baseline health (pre-hammer, after sidecar refresh)"
    else
        compose_capture_debug_logs "pre_hammer_health" 2>/dev/null || true
        test_fail "Baseline health (pre-hammer)" "$(_ctx)"
        finish_suite "Parallel Hammer"
        exit 1
    fi
fi

# Snapshot existing configs before the hammer so we can detect leakage.
api GET "/api/getConfigurations"
PRE_CONFIGS="$(printf '%s' "$HTTP_BODY" | grep -Eo '"Name"[[:space:]]*:[[:space:]]*"[^"]+"' | sed -E 's/.*:[[:space:]]*"//; s/"$//' | sort)"
PRE_COUNT="$(echo "$PRE_CONFIGS" | grep -c . || true)"
echo "Pre-hammer config count: $PRE_COUNT"
echo ""

# ── Pass 1: Prepare metadata and pre-auth all suites sequentially ────────────
# Pre-authenticate every suite *before* any background runner is launched so
# the later suites never compete with already-running hammer load against a
# single uvicorn worker.  If the API cannot handle even sequential pre-auths
# there is no point launching load.
PH_START="$(date +%s)"
_ph_subnet_slot=0

# Indexed arrays carrying suite metadata from pass 1 into pass 2.
declare -a _ph_suite_bases _ph_runner_cookies _ph_runner_csrfs _ph_runner_logs _ph_runner_subnets _ph_runner_scripts

for suite_base in "${PH_SUITE_ARRAY[@]}"; do
    suite_base="${suite_base#test_}"  # strip test_ prefix if present
    test_script="$TESTS_DIR/test_${suite_base}.sh"

    if [ ! -f "$test_script" ]; then
        echo "WARNING: $test_script not found — skipping $suite_base"
        continue
    fi

    # Per-runner isolated session directory.
    runner_dir="$RUNNERS_DIR/${suite_base}"
    mkdir -p "$runner_dir"

    runner_cookie="$runner_dir/cookies.txt"
    runner_csrf="$runner_dir/csrf_token.txt"
    runner_log="${WG_TEST_RESULTS_DIR}/logs/parallel_hammer_${suite_base}.log"
    RUNNER_LOG["$suite_base"]="$runner_log"

    _ph_subnet_slot=$(( _ph_subnet_slot + 1 ))
    _runner_subnet_octet=$(( 40 + _ph_subnet_slot ))

    # Pre-authenticate with one retry + sidecar refresh.  No background
    # runners exist yet, so the API is quiet and every pre-auth should
    # succeed cleanly unless the API itself is broken.
    preauth_ok=0
    for _ph_pa_attempt in 1 2; do
        (
            export COOKIE_FILE="$runner_cookie"
            export CSRF_TOKEN_FILE="$runner_csrf"
            authenticate 2>/dev/null
        ) && { preauth_ok=1; break; }

        if [ "$_ph_pa_attempt" -eq 1 ]; then
            echo "Pre-auth attempt 1 failed for $suite_base — refreshing sidecars and retrying..." >&2
            sleep 2
            compose_ensure_test_sidecars 2>/dev/null || true
            sleep 2
        fi
    done

    if [ "$preauth_ok" -ne 1 ]; then
        compose_capture_debug_logs "pre_auth_${suite_base}" 2>/dev/null || true
        test_fail "Pre-auth ${suite_base}" "pre-auth failed after retry — API may be unreachable"
        finish_suite "Parallel Hammer"
        exit 1
    fi

    # Store metadata for pass 2.
    _ph_suite_bases+=("$suite_base")
    _ph_runner_cookies+=("$runner_cookie")
    _ph_runner_csrfs+=("$runner_csrf")
    _ph_runner_logs+=("$runner_log")
    _ph_runner_subnets+=("$_runner_subnet_octet")
    _ph_runner_scripts+=("$test_script")
done

# Re-check health after all pre-auths complete.
echo "All suites pre-authenticated (${#_ph_suite_bases[@]}).  Re-checking baseline health..."
api GET "/api/health"
if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
    test_pass "Baseline health (post-pre-auth)"
else
    compose_capture_debug_logs "post_preauth_health" 2>/dev/null || true
    test_fail "Baseline health (post-pre-auth)" "$(_ctx)"
    finish_suite "Parallel Hammer"
    exit 1
fi

# ── Pass 2: Launch suites (optionally staggered in waves) ────────────────────
_ph_launched=0
for _ph_idx in "${!_ph_suite_bases[@]}"; do
    suite_base="${_ph_suite_bases[$_ph_idx]}"
    runner_cookie="${_ph_runner_cookies[$_ph_idx]}"
    runner_csrf="${_ph_runner_csrfs[$_ph_idx]}"
    runner_log="${_ph_runner_logs[$_ph_idx]}"
    _runner_subnet_octet="${_ph_runner_subnets[$_ph_idx]}"
    test_script="${_ph_runner_scripts[$_ph_idx]}"

    # Stagger waves in scale mode so Postgres/Redis are not slammed by all
    # suites in the same second (CI flake: API dies mid-hammer → HTTP 000).
    if [ "$PH_LAUNCH_BATCH" -gt 0 ] 2>/dev/null \
        && [ "$_ph_launched" -gt 0 ] \
        && [ $((_ph_launched % PH_LAUNCH_BATCH)) -eq 0 ]; then
        echo "Launch wave pause (${PH_LAUNCH_DELAY}s) after ${_ph_launched} runners..."
        sleep "$PH_LAUNCH_DELAY"
    fi

    # Fire the suite in a background subshell with its own isolated session.
    (
        export COOKIE_FILE="$runner_cookie"
        export CSRF_TOKEN_FILE="$runner_csrf"
        export TEST_APP_URL="${TEST_APP_URL}"
        export TEST_USERNAME="${TEST_USERNAME:-${WGD_USER:-admin}}"
        export TEST_PASSWORD="${TEST_PASSWORD:-${WGD_PASS:-admin}}"
        export CURL_INSECURE="${CURL_INSECURE:-1}"
        export WIREGATE_CONTAINER="${WIREGATE_CONTAINER:-wiregate}"
        export WG_TEST_CLIENT="${WG_TEST_CLIENT:-wiregate-test-client}"
        export WG_TEST_SUBNET_OCTET="${_runner_subnet_octet}"
        export NO_LIFECYCLE=1  # stack already up
        # Keep nested finish_suite JSON out of the mode aggregator path.
        export WG_TEST_RESULTS_DIR="$PH_NESTED_RESULTS_DIR"

        exec bash "$test_script" > "$runner_log" 2>&1
    ) &
    RUNNER_PIDS["$suite_base"]=$!
    _ph_launched=$((_ph_launched + 1))
done

echo "Launched ${#RUNNER_PIDS[@]} parallel runners."
echo ""

# If no runners were launched (e.g., all test scripts missing), bail early.
if [ ${#RUNNER_PIDS[@]} -eq 0 ]; then
    test_skip "Parallel execution" "no test scripts found — check PH_PARALLEL_SUITES"
    finish_suite "Parallel Hammer"
    exit 0
fi

# ── Wait for all runners (with timeout) ──────────────────────────────────────
PH_TIMED_OUT=()
PH_ELAPSED=0
while [ ${#RUNNER_PIDS[@]} -gt 0 ]; do
    # Check if we've exceeded the global timeout.
    now="$(date +%s)"
    PH_ELAPSED=$((now - PH_START))
    if [ "$PH_ELAPSED" -ge "$PH_TIMEOUT" ]; then
        echo "Global timeout (${PH_TIMEOUT}s) reached — killing remaining runners..."
        for suite_base in "${!RUNNER_PIDS[@]}"; do
            pid="${RUNNER_PIDS[$suite_base]}"
            kill "$pid" 2>/dev/null || true
            PH_TIMED_OUT+=("$suite_base")
        done
        break
    fi

    # Reap finished PIDs.
    for suite_base in "${!RUNNER_PIDS[@]}"; do
        pid="${RUNNER_PIDS[$suite_base]}"
        if ! kill -0 "$pid" 2>/dev/null; then
            # Child already reaped — wait returns its exit code.
            wait "$pid" 2>/dev/null && RUNNER_EXIT["$suite_base"]=0 || RUNNER_EXIT["$suite_base"]=$?
            unset "RUNNER_PIDS[$suite_base]"
        fi
    done

    # Small sleep to avoid busy-wait spinning.
    sleep 1
done

PH_DURATION=$(( $(date +%s) - PH_START ))
echo "All runners finished in ${PH_DURATION}s."
echo ""

# ── Collect per-suite results ────────────────────────────────────────────────
PH_TOTAL_PASSED=0
PH_TOTAL_FAILED=0
PH_TOTAL_SKIPPED=0
PH_FAILED_SUITES=()
PH_TIMED_OUT_SUITES=()

for suite_base in "${PH_SUITE_ARRAY[@]}"; do
    suite_base="${suite_base#test_}"  # strip test_ prefix (matches launch loop)
    test_script="$TESTS_DIR/test_${suite_base}.sh"
    [ -f "$test_script" ] || continue

    runner_log="${RUNNER_LOG[$suite_base]:-}"
    if [ ! -f "$runner_log" ]; then
        PH_FAILED_SUITES+=("$suite_base (no log)")
        continue
    fi

    # Check if this runner timed out.
    timed_out=0
    for ts in "${PH_TIMED_OUT[@]}"; do
        [ "$ts" = "$suite_base" ] && timed_out=1 && break
    done
    if [ "$timed_out" -eq 1 ]; then
        PH_TIMED_OUT_SUITES+=("$suite_base")
        # Parse what we can from the partial log.
    fi

    # Parse the summary section from the runner's log (strip ANSI codes first).
    raw_summary=$(grep -A4 "^Test Summary:" "$runner_log" 2>/dev/null | sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' || true)
    if [ -n "$raw_summary" ]; then
        total=$(echo "$raw_summary" | grep -Eo 'Total:[[:space:]]*[0-9]+' | grep -Eo '[0-9]+' || echo 0)
        passed=$(echo "$raw_summary" | grep -Eo 'Passed:[[:space:]]*[0-9]+' | grep -Eo '[0-9]+' || echo 0)
        failed=$(echo "$raw_summary" | grep -Eo 'Failed:[[:space:]]*[0-9]+' | grep -Eo '[0-9]+' || echo 0)
        skipped=$(echo "$raw_summary" | grep -Eo 'Skipped:[[:space:]]*[0-9]+' | grep -Eo '[0-9]+' || echo 0)
    fi
    # Fallback: count pass/fail markers directly from the log if summary parse fails.
    # NOTE: `grep -c` already prints "0" and exits non-zero on no match, so a
    # trailing `|| echo 0` would append a SECOND "0" — yielding a two-line value
    # ("0\n0") that breaks the integer arithmetic below.  Use `|| true` to keep
    # grep's single count line while neutralizing its exit code.
    if [ "${passed:-0}" -eq 0 ] && [ "${failed:-0}" -eq 0 ]; then
        raw_body=$(sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' "$runner_log" 2>/dev/null || cat "$runner_log")
        passed=$(echo "$raw_body" | grep -cE '✓' 2>/dev/null || true)
        failed=$(echo "$raw_body" | grep -cE '✗' 2>/dev/null || true)
        skipped=$(echo "$raw_body" | grep -cE '⊘' 2>/dev/null || true)
    fi

    # Normalize to a single integer — guards the arithmetic below against empty
    # or multi-line values from any of the parsing paths above.
    passed=$(printf '%s' "${passed:-0}"  | grep -Eo '[0-9]+' | head -1); passed=${passed:-0}
    failed=$(printf '%s' "${failed:-0}"  | grep -Eo '[0-9]+' | head -1); failed=${failed:-0}
    skipped=$(printf '%s' "${skipped:-0}" | grep -Eo '[0-9]+' | head -1); skipped=${skipped:-0}

    PH_TOTAL_PASSED=$((PH_TOTAL_PASSED + passed))
    PH_TOTAL_FAILED=$((PH_TOTAL_FAILED + failed))
    PH_TOTAL_SKIPPED=$((PH_TOTAL_SKIPPED + skipped))

    total=$((passed + failed + skipped))
    exit_code="${RUNNER_EXIT[$suite_base]:-1}"

    # Check failure rate.
    fail_rate="0"
    [ "$total" -gt 0 ] && fail_rate=$(awk "BEGIN { printf \"%.3f\", $failed / $total }")

    status_icon="✓"
    if [ "$failed" -gt 0 ] && awk "BEGIN { exit ($fail_rate > $PH_MAX_FAILURE_RATE ? 0 : 1) }" 2>/dev/null; then
        status_icon="✗"
    fi
    [ "$timed_out" -eq 1 ] && status_icon="⏱"

    printf "  %s %-22s  exit=%-3s  pass=%-3s  fail=%-3s  skip=%-3s  fail_rate=%.1f%%\n" \
        "$status_icon" "$suite_base" "$exit_code" "$passed" "$failed" "$skipped" \
        "$(awk "BEGIN { printf \"%.1f\", $fail_rate * 100 }")"

    # Flag suites with excessive failures.  A non-zero exit from the runner
    # is expected when tests fail; only flag when the failure rate actually
    # exceeds the configured threshold (default 5%), or the suite timed out.
    if [ "$timed_out" -eq 1 ]; then
        PH_FAILED_SUITES+=("${suite_base} (timed out)")
    elif awk "BEGIN { exit ($fail_rate > $PH_MAX_FAILURE_RATE ? 0 : 1) }" 2>/dev/null; then
        PH_FAILED_SUITES+=("${suite_base} (fail_rate=$(awk "BEGIN { printf \"%.0f\", $fail_rate * 100 }")% > $(awk "BEGIN { printf \"%.0f\", $PH_MAX_FAILURE_RATE * 100 }")%)")
    fi
done

echo ""

# ── Interference detection ───────────────────────────────────────────────────
echo "--- Interference Detection ---"

# 1. Check for config-name leakage: configs created by one runner appearing
#    in another runner's API responses.
api GET "/api/getConfigurations"
POST_CONFIGS="$(printf '%s' "$HTTP_BODY" | grep -Eo '"Name"[[:space:]]*:[[:space:]]*"[^"]+"' | sed -E 's/.*:[[:space:]]*"//; s/"$//' | sort)"
POST_COUNT="$(echo "$POST_CONFIGS" | grep -c . || true)"

# Expected config-name prefixes (the union of all suites we ran).
KNOWN_PREFIXES=()
for suite_base in "${PH_SUITE_ARRAY[@]}"; do
    case "$suite_base" in
        backups)           KNOWN_PREFIXES+=("TB_") ;;
        peers)             KNOWN_PREFIXES+=("TP_") ;;
        peer_jobs)         KNOWN_PREFIXES+=("TPJ_") ;;
        peer_jobs_exec)    KNOWN_PREFIXES+=("EXEC_S_") ;;
        configs)           KNOWN_PREFIXES+=("TC_") ;;
        iptables_scripts)  KNOWN_PREFIXES+=("TI_") ;;
        misc)              KNOWN_PREFIXES+=("TM_") ;;
        observability)     KNOWN_PREFIXES+=("TO_") ;;
        sse)               KNOWN_PREFIXES+=("TSSE_") ;;
        mesh)              KNOWN_PREFIXES+=("mesh_a") ;;
        awg)               KNOWN_PREFIXES+=("TAWG_") ;;
        cps|welcome)       ;;  # read-only, no configs created
    esac
done

# Any config in POST_CONFIGS that wasn't in PRE_CONFIGS and doesn't match
# a known prefix is suspect.
LEAKED=""
while IFS= read -r cfg; do
    [ -z "$cfg" ] && continue
    # Skip pre-existing configs.
    if echo "$PRE_CONFIGS" | grep -qxF "$cfg" 2>/dev/null; then
        continue
    fi
    # Check against known prefixes.
    matched=0
    for prefix in "${KNOWN_PREFIXES[@]}"; do
        if [[ "$cfg" == ${prefix}* ]]; then
            matched=1
            break
        fi
    done
    if [ "$matched" -eq 0 ]; then
        LEAKED="${LEAKED}${cfg}"$'\n'
    fi
done <<< "$POST_CONFIGS"

if [ -z "$LEAKED" ]; then
    test_pass "Config-name isolation (no cross-suite leakage)"
else
    leaked_count=$(echo "$LEAKED" | grep -c . || true)
    if [ "$PH_STRICT_INTERFERENCE" = "1" ]; then
        test_fail "Config-name isolation (no cross-suite leakage)" \
            "${leaked_count} unexpected config(s): $(echo "$LEAKED" | tr '\n' ' ')"
    else
        test_pass "Config-name isolation (${leaked_count} unexpected — strict=0)"
    fi
fi

# 2. Verify no suite's log contains another suite's config prefix.
INTERFERENCE_FOUND=0
for suite_base in "${PH_SUITE_ARRAY[@]}"; do
    runner_log="${RUNNER_LOG[$suite_base]:-}"
    [ -f "$runner_log" ] || continue

    # Determine which prefix THIS suite is expected to see.
    case "$suite_base" in
        backups)           my_prefix="TB_" ;;
        peers)             my_prefix="TP_" ;;
        peer_jobs)         my_prefix="TPJ_" ;;
        peer_jobs_exec)    my_prefix="EXEC_S_" ;;
        configs)           my_prefix="TC_" ;;
        iptables_scripts)  my_prefix="TI_" ;;
        misc)              my_prefix="TM_" ;;
        observability)     my_prefix="TO_" ;;
        sse)               my_prefix="TSSE_" ;;
        mesh)              my_prefix="mesh_a" ;;
        awg)               my_prefix="TAWG_" ;;
        *)                 continue ;;  # read-only suites have no prefix
    esac

    # Check if any OTHER prefix appears in this suite's log body lines.
    # Strip ANSI codes for reliable matching.
    clean_log="$(sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' "$runner_log" 2>/dev/null || cat "$runner_log")"
    for other_prefix in "${KNOWN_PREFIXES[@]}"; do
        [ "$other_prefix" = "$my_prefix" ] && continue
        if echo "$clean_log" | grep -qE "\"${other_prefix}[0-9]+\"" 2>/dev/null; then
            INTERFERENCE_FOUND=1
            echo "  INTERFERENCE: $suite_base log contains $other_prefix config reference"
        fi
    done
done

if [ "$INTERFERENCE_FOUND" -eq 0 ]; then
    test_pass "Log isolation (no cross-suite config references)"
else
    if [ "$PH_STRICT_INTERFERENCE" = "1" ]; then
        test_fail "Log isolation (no cross-suite config references)" \
            "found cross-suite config references (see above)"
    else
        test_pass "Log isolation (cross-suite references found — strict=0)"
    fi
fi

# ── Post-hammer health check (with recovery window) ──────────────────────────
# Heavy parallel load can briefly wedge the dashboard-proxy; give the same
# settle budget as the pre-hammer probe before declaring the API dead.
_ph_post_ok=0
for _ph_try in $(seq 1 30); do
    api GET "/api/health"
    if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
        _ph_post_ok=1
        break
    fi
    if [ $((_ph_try % 5)) -eq 0 ]; then
        compose_ensure_test_sidecars 2>/dev/null || true
    fi
    sleep 2
done
if [ "$_ph_post_ok" -eq 1 ]; then
    test_pass "Post-hammer health endpoint"
else
    _ph_kind="$(wg_container_liveness)"
    compose_capture_debug_logs "post_hammer_health" 2>/dev/null || true
    wg_capture_forensics "post-hammer-health" || true
    test_fail "Post-hammer health endpoint" "dashboard ${_ph_kind}; $(_ctx)"
fi

# ── Post-hammer recovery: can we still create/delete? ────────────────────────
# A frozen event loop will not recover in a few retries; don't sit on 10s
# connection timeouts for auth and a create when the process is already wedged.
if [ "${_ph_post_ok:-0}" -ne 1 ]; then
    _ph_kind="$(wg_container_liveness)"
    test_fail "Post-hammer recovery auth" "skipped: dashboard ${_ph_kind}"
    test_fail "Post-hammer create configuration" "skipped: dashboard ${_ph_kind}"
    _ph_auth_ok=0
else
_ph_auth_ok=0
for _ph_try in 1 2 3; do
    if ensure_session 2>/dev/null || authenticate 2>/dev/null; then
        _ph_auth_ok=1
        break
    fi
    compose_ensure_test_sidecars 2>/dev/null || true
    sleep 2
done
if [ "$_ph_auth_ok" -ne 1 ]; then
    compose_capture_debug_logs "post_hammer_recovery" 2>/dev/null || true
    wg_capture_forensics "post-hammer-recovery" || true
    test_fail "Post-hammer recovery auth" "could not authenticate — dashboard $(wg_container_liveness)"
fi
recovery_cfg="PH_recover_$(date +%s | cut -c6-)"
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${recovery_cfg}\",\"Address\":\"10.200.0.1/24\",\"ListenPort\":62000,\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if assert_ok "Post-hammer create configuration"; then
    api POST "/api/deleteConfiguration" "{\"Name\":\"${recovery_cfg}\"}"
    if assert_ok "Post-hammer delete configuration"; then
        :
    fi
fi
fi

# ── Final verdict ────────────────────────────────────────────────────────────
echo ""
echo "=========================================="
echo "Parallel Hammer Verdict"
echo "=========================================="
echo "Duration:       ${PH_DURATION}s"
echo "Runners:        ${#PH_SUITE_ARRAY[@]} launched"
echo "Timed out:      ${#PH_TIMED_OUT_SUITES[@]}"
echo "Across suites — Passed: $PH_TOTAL_PASSED  Failed: $PH_TOTAL_FAILED  Skipped: $PH_TOTAL_SKIPPED"
if [ ${#PH_FAILED_SUITES[@]} -gt 0 ]; then
    echo ""
    echo "Failed / degraded suites:"
    for s in "${PH_FAILED_SUITES[@]}"; do
        echo "  - $s"
    done
fi
echo "Per-runner logs: ${WG_TEST_RESULTS_DIR}/logs/parallel_hammer_*.log"
echo "=========================================="
echo ""

# Exit 0 only if everything passed.
if [ "${#PH_FAILED_SUITES[@]}" -gt 0 ] || [ "${#PH_TIMED_OUT_SUITES[@]}" -gt 0 ]; then
    compose_capture_debug_logs "ph_failed_suites" 2>/dev/null || true
    finish_suite "Parallel Hammer"
    exit 1
fi

finish_suite "Parallel Hammer"
exit 0
