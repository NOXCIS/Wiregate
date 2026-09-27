#!/bin/bash
# Stress / load suite — concurrent storms against the live WireGate API.
#
# Opt-in (heavy): run via `WG_RUN_STRESS=1 scripts/tests/run_all_tests.sh`, or
# standalone against an already-running stack:
#   TEST_APP_URL=https://127.0.0.1:6060 NO_LIFECYCLE=1 bash scripts/tests/test_stress.sh
#
# Strict criteria: every storm must hit 100% success (HTTP 200, and status:true
# for logical-mutation storms) and the server must stay healthy/responsive
# afterward.  All work happens on isolated SS_* configs that are torn down per
# section and via an EXIT trap, so shared configs (ADMINS, …) are never touched.
#
# Tunables (defaults recreate the canonical run):
#   STRESS_READ_STORM=480       concurrent reads in each read storm
#   STRESS_CHURN_ROUNDS=3       config-churn rounds
#   STRESS_CHURN_CONFIGS=8      configs created per churn round
#   STRESS_PEERS_PER_CONFIG=10  bulk peers added per churn config
#   STRESS_POST_STORM=160       concurrent "safe" POSTs
#   STRESS_JOBS_ROUNDS=3        peer schedule-job create/read rounds
#   STRESS_JOBS_PEERS=10        peers (and per-round jobs) in the peer-jobs storm
#   STRESS_WEIR_ROUNDS=3        traffic-weir rate-limit rounds
#   STRESS_WEIR_PEERS=8         shaped peers per weir round
#   STRESS_TUNNEL_ROUNDS=5      wg-tcp-tunnel enable/disable rounds
#   STRESS_TUNNEL_CONFIGS=4     configs cycled per tunnel round
#   STRESS_CONCURRENCY=40       max in-flight curls per wave
#   STRESS_RECOVER_TRIES=12     health polls when the dashboard drops mid-churn
#   STRESS_RECOVER_WAIT=15      seconds between recovery polls
#   STRESS_SETTLE_SEC=2           pause after bulk peer adds before read storms
set -uo pipefail

if [ -z "${BASH_VERSION:-}" ]; then
    echo "test_stress.sh requires bash (process substitution / arrays)" >&2
    exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "stress"

# ── Tunables ─────────────────────────────────────────────────────────────────
STRESS_READ_STORM="${STRESS_READ_STORM:-480}"
STRESS_CHURN_ROUNDS="${STRESS_CHURN_ROUNDS:-3}"
STRESS_CHURN_CONFIGS="${STRESS_CHURN_CONFIGS:-8}"
STRESS_PEERS_PER_CONFIG="${STRESS_PEERS_PER_CONFIG:-10}"
STRESS_POST_STORM="${STRESS_POST_STORM:-160}"
STRESS_JOBS_ROUNDS="${STRESS_JOBS_ROUNDS:-3}"
STRESS_JOBS_PEERS="${STRESS_JOBS_PEERS:-10}"
STRESS_WEIR_ROUNDS="${STRESS_WEIR_ROUNDS:-3}"
STRESS_WEIR_PEERS="${STRESS_WEIR_PEERS:-8}"
STRESS_TUNNEL_ROUNDS="${STRESS_TUNNEL_ROUNDS:-5}"
STRESS_TUNNEL_CONFIGS="${STRESS_TUNNEL_CONFIGS:-4}"
STRESS_CONCURRENCY="${STRESS_CONCURRENCY:-40}"
STRESS_RECOVER_TRIES="${STRESS_RECOVER_TRIES:-12}"
STRESS_RECOVER_WAIT="${STRESS_RECOVER_WAIT:-15}"
STRESS_SETTLE_SEC="${STRESS_SETTLE_SEC:-2}"
# getPeerScheduleJobLogs(requestAll=true) scans the full log table; at hammer scale
# (100 rounds × 100 peers) responses can exceed the default 60s curl max-time.
STRESS_JOBS_LOG_TIMEOUT="${STRESS_JOBS_LOG_TIMEOUT:-$(
    jobs=$((STRESS_JOBS_ROUNDS * STRESS_JOBS_PEERS))
    if [ "$jobs" -ge 5000 ]; then echo 300
    elif [ "$jobs" -ge 1000 ]; then echo 180
    else echo 60; fi
)}"
STRESS_JOBS_LOG_RETRIES="${STRESS_JOBS_LOG_RETRIES:-3}"

TS="$(date +%s | cut -c6-)"
TAB="$(printf '\t')"

# Track every config we create so the EXIT trap can reclaim them even if a
# section aborts mid-way.  Stored as a newline-delimited set in a temp file.
CREATED_CONFIGS_FILE="$(mktemp /tmp/wg_stress_cfgs.XXXXXX)"

track_config()   { printf '%s\n' "$1" >> "$CREATED_CONFIGS_FILE"; }
untrack_config() { [ -f "$CREATED_CONFIGS_FILE" ] && grep -vxF "$1" "$CREATED_CONFIGS_FILE" > "${CREATED_CONFIGS_FILE}.t" 2>/dev/null && mv "${CREATED_CONFIGS_FILE}.t" "$CREATED_CONFIGS_FILE"; }

delete_config() {
    local name="$1"
    api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1
    untrack_config "$name"
}

# Set when the dashboard stays unreachable.  Later phases must not each burn
# a full recovery window (that cascade was ~20 min per frozen stress run).
stress_abort=0

cleanup_stress() {
    [ -f "$CREATED_CONFIGS_FILE" ] || return 0
    if [ "${stress_abort:-0}" = 1 ]; then
        echo "[stress] skipping config cleanup: dashboard frozen — compose teardown reclaims the stack" >&2
        rm -f "$CREATED_CONFIGS_FILE" "${CREATED_CONFIGS_FILE}.t"
        return 0
    fi
    local name
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1
    done < "$CREATED_CONFIGS_FILE"
    rm -f "$CREATED_CONFIGS_FILE" "${CREATED_CONFIGS_FILE}.t"
}
trap cleanup_stress EXIT

# ── Rate-limit pacer ─────────────────────────────────────────────────────────
# The dashboard enforces a per-session sliding-window cap (1000 requests / 60s,
# see Src/wiregate/modules/Security/SecurityMiddleware.py).  When TESTING_MODE
# is active the middleware skips rate-limiting entirely, so we also disable the
# client-side pacer to avoid pointless sleeps.  Set STRESS_RATE_BUDGET=0 to
# force-disable pacing regardless of test mode.
if container_exec 'echo "${TESTING_MODE:-}"' 2>/dev/null | grep -qix 'true'; then
    RATE_BUDGET=0   # server-side rate limiting is off — don't pace
elif [ "${STRESS_RATE_BUDGET:-}" = "0" ]; then
    RATE_BUDGET=0
else
    RATE_BUDGET="${STRESS_RATE_BUDGET:-850}"
fi
RATE_WINDOW="${STRESS_RATE_WINDOW:-60}"
_win_start="$(date +%s)"
_win_count=0

# rate_reserve N — account for N upcoming requests, pausing for the rest of the
# window first if they would not fit the remaining budget.
# When RATE_BUDGET=0, this is a no-op.
rate_reserve() {
    [ "$RATE_BUDGET" = "0" ] && return 0
    local n="$1" now elapsed waitfor
    now="$(date +%s)"; elapsed=$((now - _win_start))
    if [ "$elapsed" -ge "$RATE_WINDOW" ]; then
        _win_start="$now"; _win_count=0; elapsed=0
    fi
    if [ $((_win_count + n)) -gt "$RATE_BUDGET" ]; then
        waitfor=$((RATE_WINDOW - elapsed + 2))
        if [ "$waitfor" -gt 0 ]; then
            echo "[rate] window budget reached (${_win_count}/${RATE_BUDGET}); pausing ${waitfor}s to respect the server rate limit..."
            sleep "$waitfor"
        fi
        _win_start="$(date +%s)"; _win_count=0
    fi
    _win_count=$((_win_count + n))
}

# ── Dashboard liveness ───────────────────────────────────────────────────────
# Churn round 5+ at max settings can temporarily wedge the API; poll /health
# and back off instead of burning hours on HTTP 000 sequential cleanups.
dashboard_reachable() {
    api GET "/api/health"
    [ "$HTTP_STATUS" = "200" ] \
        && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'
}

wait_for_dashboard() {
    local label="$1" tries="${2:-$STRESS_RECOVER_TRIES}" wait="${3:-$STRESS_RECOVER_WAIT}"
    local i=1
    if [ "${stress_abort:-0}" = 1 ]; then
        return 1
    fi
    dashboard_reachable && return 0
    while [ "$i" -le "$tries" ]; do
        echo "[stress] ${label}: dashboard unreachable; waiting ${wait}s (${i}/${tries})..."
        sleep "$wait"
        dashboard_reachable && return 0
        i=$((i + 1))
    done
    return 1
}

require_dashboard() {
    local label="$1"
    if wait_for_dashboard "$label"; then
        return 0
    fi
    stress_abort=1
    wg_capture_forensics "${label}"
    test_fail "$label" "dashboard unreachable after ${STRESS_RECOVER_TRIES}x${STRESS_RECOVER_WAIT}s recovery wait ($(wg_container_liveness))"
    return 1
}

# ── Concurrency engine ───────────────────────────────────────────────────────
# urlenc STR — percent-encode for query params (peer keys carry /, +, =).
urlenc() {
    printf '%s' "$1" | python3 -c "import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.read()), end='')" 2>/dev/null || printf '%s' "$1"
}

# all_peer_ids [BODY] — every peer "id" (== public key) in a config-info body.
all_peer_ids() {
    printf '%s' "${1:-$HTTP_BODY}" \
        | grep -Eo '"id"[[:space:]]*:[[:space:]]*"[^"]+"' \
        | sed -E 's/.*:[[:space:]]*"//; s/"$//'
}

# all_job_ids [BODY] — every peer-schedule-job "JobID" in a config-info body.
all_job_ids() {
    printf '%s' "${1:-$HTTP_BODY}" \
        | grep -Eo '"JobID"[[:space:]]*:[[:space:]]*"[^"]+"' \
        | sed -E 's/.*:[[:space:]]*"//; s/"$//'
}

# _run_jobs JOBFILE MODE OUTDIR — run one wave-batched pass of JOBFILE.
#   Echoes the number of successful jobs; appends any job that came back 429
#   (rate-limited backpressure, not a real failure) to OUTDIR/retry, 401 jobs
#   to OUTDIR/auth_retry for one re-auth pass, HTTP 000 / transport errors
#   to OUTDIR/conn_retry for one recovery pass, and other logical/HTTP
#   failures to OUTDIR/fail_retry for one settle-and-retry pass.
_run_jobs() {
    local jobfile="$1" mode="$2" outdir="$3"
    local conc="$STRESS_CONCURRENCY" csrf i=0 total ok=0 c n
    csrf="$(get_csrf_token)"
    : > "$outdir/retry"
    : > "$outdir/auth_retry"
    : > "$outdir/conn_retry"
    : > "$outdir/fail_retry"
    while IFS="$TAB" read -r m path body; do
        [ -n "$m" ] || continue
        i=$((i + 1))
        printf '%s%s%s%s%s\n' "$m" "$TAB" "$path" "$TAB" "$body" > "$outdir/$i.job"
        {
            o=("${CURL_BASE_OPTS[@]}" -X "$m" -b "$COOKIE_FILE" \
                -o "$outdir/$i.body" -w '%{http_code}\n' \
                -H "Content-Type: application/json")
            [ "$m" != "GET" ] && [ -n "$csrf" ] && o+=(-H "X-CSRF-Token: $csrf")
            [ -n "$body" ] && o+=(--data "$body")
            curl "${o[@]}" "${TEST_APP_URL}${path}" > "$outdir/$i.code" 2>/dev/null \
                || printf '000\n' > "$outdir/$i.code"
        } &
        [ $((i % conc)) -eq 0 ] && wait
    done < "$jobfile"
    wait
    total=$i
    for n in $(seq 1 "$total"); do
        c="$(cat "$outdir/$n.code" 2>/dev/null | tr -d '[:space:]')"
        if [ "$c" = "200" ]; then
            if [ "$mode" = "status" ]; then
                if grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/$n.body" 2>/dev/null; then
                    ok=$((ok + 1))
                else
                    cat "$outdir/$n.job" >> "$outdir/fail_retry"
                fi
            else
                ok=$((ok + 1))
            fi
        elif [ "$c" = "429" ]; then
            cat "$outdir/$n.job" >> "$outdir/retry"
        elif [ "$c" = "401" ]; then
            cat "$outdir/$n.job" >> "$outdir/auth_retry"
        elif [ "$c" = "000" ] || [ -z "$c" ]; then
            cat "$outdir/$n.job" >> "$outdir/conn_retry"
        else
            cat "$outdir/$n.job" >> "$outdir/fail_retry"
        fi
    done

    if [ -s "$outdir/auth_retry" ]; then
        wait_for_dashboard "auth retry" 6 5 >&2 || true
        if refresh_session 2>/dev/null; then
            csrf="$(get_csrf_token)"
            i=0
            while IFS="$TAB" read -r m path body; do
                [ -n "$m" ] || continue
                i=$((i + 1))
                {
                    o=("${CURL_BASE_OPTS[@]}" -X "$m" -b "$COOKIE_FILE" \
                        -o "$outdir/auth.$i.body" -w '%{http_code}\n' \
                        -H "Content-Type: application/json")
                    [ "$m" != "GET" ] && [ -n "$csrf" ] && o+=(-H "X-CSRF-Token: $csrf")
                    [ -n "$body" ] && o+=(--data "$body")
                    curl "${o[@]}" "${TEST_APP_URL}${path}" > "$outdir/auth.$i.code" 2>/dev/null \
                        || printf '000\n' > "$outdir/auth.$i.code"
                } &
                [ $((i % conc)) -eq 0 ] && wait
            done < "$outdir/auth_retry"
            wait
            i=0
            while IFS="$TAB" read -r m path body; do
                [ -n "$m" ] || continue
                i=$((i + 1))
                c="$(cat "$outdir/auth.$i.code" 2>/dev/null | tr -d '[:space:]')"
                if [ "$c" = "200" ]; then
                    if [ "$mode" = "status" ]; then
                        grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/auth.$i.body" 2>/dev/null && ok=$((ok + 1))
                    else
                        ok=$((ok + 1))
                    fi
                elif [ "$c" = "000" ] || [ -z "$c" ]; then
                    printf '%s%s%s%s%s\n' "$m" "$TAB" "$path" "$TAB" "$body" >> "$outdir/conn_retry"
                fi
            done < "$outdir/auth_retry"
        else
            : > "$outdir/auth_retry"
        fi
    fi

    if [ -s "$outdir/conn_retry" ]; then
        # Diagnostics to stderr: parallel_jobs captures _run_jobs' stdout as the
        # success count, and these retry notices would break "ok=$((ok + r))".
        wait_for_dashboard "connection retry" 8 5 >&2 || true
        refresh_session 2>/dev/null || true
        csrf="$(get_csrf_token)"
        i=0
        while IFS="$TAB" read -r m path body; do
            [ -n "$m" ] || continue
            i=$((i + 1))
            {
                o=("${CURL_BASE_OPTS[@]}" -X "$m" -b "$COOKIE_FILE" \
                    -o "$outdir/conn.$i.body" -w '%{http_code}\n' \
                    -H "Content-Type: application/json")
                [ "$m" != "GET" ] && [ -n "$csrf" ] && o+=(-H "X-CSRF-Token: $csrf")
                [ -n "$body" ] && o+=(--data "$body")
                curl "${o[@]}" "${TEST_APP_URL}${path}" > "$outdir/conn.$i.code" 2>/dev/null \
                    || printf '000\n' > "$outdir/conn.$i.code"
            } &
            [ $((i % conc)) -eq 0 ] && wait
        done < "$outdir/conn_retry"
        wait
        for n in $(seq 1 "$i"); do
            c="$(cat "$outdir/conn.$n.code" 2>/dev/null | tr -d '[:space:]')"
            if [ "$c" = "200" ]; then
                if [ "$mode" = "status" ]; then
                    grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/conn.$n.body" 2>/dev/null && ok=$((ok + 1))
                else
                    ok=$((ok + 1))
                fi
            fi
        done
    fi

    if [ -s "$outdir/fail_retry" ]; then
        sleep "$STRESS_SETTLE_SEC"
        refresh_session 2>/dev/null || true
        csrf="$(get_csrf_token)"
        i=0
        while IFS="$TAB" read -r m path body; do
            [ -n "$m" ] || continue
            i=$((i + 1))
            {
                o=("${CURL_BASE_OPTS[@]}" -X "$m" -b "$COOKIE_FILE" \
                    -o "$outdir/fail.$i.body" -w '%{http_code}\n' \
                    -H "Content-Type: application/json")
                [ "$m" != "GET" ] && [ -n "$csrf" ] && o+=(-H "X-CSRF-Token: $csrf")
                [ -n "$body" ] && o+=(--data "$body")
                curl "${o[@]}" "${TEST_APP_URL}${path}" > "$outdir/fail.$i.code" 2>/dev/null \
                    || printf '000\n' > "$outdir/fail.$i.code"
            } &
            [ $((i % conc)) -eq 0 ] && wait
        done < "$outdir/fail_retry"
        wait
        for n in $(seq 1 "$i"); do
            c="$(cat "$outdir/fail.$n.code" 2>/dev/null | tr -d '[:space:]')"
            if [ "$c" = "200" ]; then
                if [ "$mode" = "status" ]; then
                    grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/fail.$n.body" 2>/dev/null && ok=$((ok + 1))
                else
                    ok=$((ok + 1))
                fi
            fi
        done
    fi

    echo "$ok"
}

# _stress_curl_max_time_begin SEC / _stress_curl_max_time_end — temporarily
# override CURL_BASE_OPTS --max-time (used for heavy getPeerScheduleJobLogs storms).
_stress_saved_curl=()
_stress_curl_max_time_begin() {
    local max_time="$1"
    _stress_saved_curl=("${CURL_BASE_OPTS[@]}")
    local -a rebuilt=() skip=0 opt
    for opt in "${CURL_BASE_OPTS[@]}"; do
        if [ "$opt" = "--max-time" ]; then skip=1; continue; fi
        if [ "$skip" = "1" ]; then skip=0; continue; fi
        rebuilt+=("$opt")
    done
    rebuilt+=(--max-time "$max_time")
    CURL_BASE_OPTS=("${rebuilt[@]}")
}
_stress_curl_max_time_end() {
    [ "${#_stress_saved_curl[@]}" -gt 0 ] && CURL_BASE_OPTS=("${_stress_saved_curl[@]}")
}

# _stress_wait_job_logs CFG — probe log endpoint before a parallel read storm.
_stress_wait_job_logs() {
    local cfg="$1" tries="${2:-8}" wait="${3:-5}" i=1
    while [ "$i" -le "$tries" ]; do
        _stress_curl_max_time_begin "$STRESS_JOBS_LOG_TIMEOUT"
        api GET "/api/getPeerScheduleJobLogs/${cfg}?requestAll=false"
        _stress_curl_max_time_end
        [ "$HTTP_STATUS" = "200" ] && return 0
        sleep "$wait"
        i=$((i + 1))
    done
    return 1
}

# parallel_jobs_log_reads LABEL CFG — parallel GET storm with extended timeout + retries.
parallel_jobs_log_reads() {
    local label="$1" cfg="$2" jf pass attempt=1 max="$STRESS_JOBS_LOG_RETRIES"
    jf="$(mktemp /tmp/wg_joblog.XXXXXX)"; : > "$jf"
    for pass in 1 2 3 4 5 6; do
        printf 'GET%s/api/getPeerScheduleJobLogs/%s?requestAll=false%s\n' "$TAB" "$cfg" "$TAB" >> "$jf"
    done
    while [ "$attempt" -le "$max" ]; do
        _stress_curl_max_time_begin "$STRESS_JOBS_LOG_TIMEOUT"
        parallel_jobs "$label" http "$jf"
        local rc=$?
        _stress_curl_max_time_end
        if [ "$rc" -eq 0 ]; then
            rm -f "$jf"
            return 0
        fi
        if [ "$attempt" -ge "$max" ]; then
            rm -f "$jf"
            return 1
        fi
        echo "[stress] ${label}: retrying after ${STRESS_SETTLE_SEC}s settle (${attempt}/${max})..."
        sleep "$STRESS_SETTLE_SEC"
        _stress_wait_job_logs "$cfg" 4 5 || true
        attempt=$((attempt + 1))
    done
    rm -f "$jf"
    return 1
}

# parallel_jobs LABEL MODE JOBFILE
#   JOBFILE: one "METHOD<TAB>PATH<TAB>BODY" per line (BODY optional).
#   MODE=http   success = HTTP 200 (endpoint stayed responsive under load).
#   MODE=status success = HTTP 200 AND body has "status": true (logical win).
# Fires requests in waves capped at STRESS_CONCURRENCY.  Requests that hit the
# server's rate limit (429) are not failures — they are retried after backing
# off a full window — so the strict 100% check reflects genuine success/failure
# rather than backpressure.  Other transient failures retry once per job inside
# _run_jobs after STRESS_SETTLE_SEC.  Emits one pass/fail named "LABEL (ok/total)".
parallel_jobs() {
    local label="$1" mode="$2" jobfile="$3"
    local total ok=0 attempt=0 max="${STRESS_RETRY_MAX:-5}" tmpd r
    if [ "${stress_abort:-0}" = 1 ]; then
        echo "[stress] skipping ${label}: dashboard frozen earlier in this suite" >&2
        return 2
    fi
    total="$(grep -c . "$jobfile" 2>/dev/null || echo 0)"
    tmpd="$(mktemp -d /tmp/wg_pj.XXXXXX)"
    cp "$jobfile" "$tmpd/cur"
    while :; do
        rate_reserve "$(grep -c . "$tmpd/cur" 2>/dev/null || echo 0)"
        r="$(_run_jobs "$tmpd/cur" "$mode" "$tmpd")"
        # _run_jobs must print ONLY the success count on stdout; guard the
        # arithmetic so one leaked diagnostic line can't abort every
        # remaining wave with "operand expected" and corrupt the counts.
        if ! [[ "$r" =~ ^[0-9]+$ ]]; then
            echo "[stress] WARN: non-numeric success count from _run_jobs — salvaging first token" >&2
            r="$(printf '%s\n' "$r" | head -n1 | tr -cd '0-9')"
            [ -n "$r" ] || r=0
        fi
        ok=$((ok + r))
        if [ ! -s "$tmpd/retry" ] || [ "$attempt" -ge "$max" ]; then
            break
        fi
        attempt=$((attempt + 1))
        echo "[rate] $(grep -c . "$tmpd/retry") request(s) hit the rate limit; backing off ${RATE_WINDOW}s (retry $attempt/$max)..."
        sleep "$RATE_WINDOW"
        _win_start="$(date +%s)"; _win_count=0
        mv "$tmpd/retry" "$tmpd/cur"
    done
    rm -rf "$tmpd"
    if [ "$total" -gt 0 ] && [ "$ok" -eq "$total" ]; then
        test_pass "$label ($ok/$total = 100%)"
        return 0
    fi
    if [ "$total" -gt 0 ] && [ "$ok" -eq 0 ] && ! check_session 2>/dev/null; then
        stress_abort=1
        wg_capture_forensics "session-lost"
        test_fail "$label" "0/$total succeeded — dashboard $(wg_container_liveness); see test-results/logs/stress.log"
        return 2
    fi
    test_fail "$label" "$ok/$total succeeded (expected $total); see test-results/logs/stress.log"
    return 1
}

# gen_repeat N METHOD PATH [BODY] — emit N identical job lines to stdout.
gen_repeat() {
    local n="$1" m="$2" path="$3" body="${4:-}" i
    for i in $(seq 1 "$n"); do printf '%s%s%s%s%s\n' "$m" "$TAB" "$path" "$TAB" "$body"; done
}

echo "=========================================="
echo "WireGate Stress / Load Tests"
echo "=========================================="
echo "read_storm=${STRESS_READ_STORM} churn=${STRESS_CHURN_ROUNDS}x${STRESS_CHURN_CONFIGS} peers/cfg=${STRESS_PEERS_PER_CONFIG}"
echo "post_storm=${STRESS_POST_STORM} jobs=${STRESS_JOBS_ROUNDS}x${STRESS_JOBS_PEERS} weir=${STRESS_WEIR_ROUNDS}x${STRESS_WEIR_PEERS} tunnel=${STRESS_TUNNEL_ROUNDS}x${STRESS_TUNNEL_CONFIGS} concurrency=${STRESS_CONCURRENCY}"
echo ""

ensure_session || { finish_suite "Stress / Load"; exit $?; }
echo ""

# ── Pre-clean stale stress configs ───────────────────────────────────────────
# A prior aborted run can leave SS_*/sw* configs squatting on our fixed ports.
# The EXIT trap only fires on clean exits, so reclaim leftovers up front.
api GET "/api/getConfigurations"
stale="$(printf '%s' "$HTTP_BODY" | grep -Eo '"Name"[[:space:]]*:[[:space:]]*"(SS_[^"]*|sw[0-9][^"]*)"' | sed -E 's/.*:[[:space:]]*"//; s/"$//' | sort -u)"
if [ -n "$stale" ]; then
    n=0
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1
        n=$((n + 1))
    done <<< "$stale"
    echo "Pre-clean: removed ${n} stale stress config(s)."
fi

# ── Baseline ─────────────────────────────────────────────────────────────────
api GET "/api/health"
if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
    test_pass "Baseline health endpoint"
else
    test_fail "Baseline health endpoint" "$(_ctx)"
fi
api GET "/api/validateAuthentication"
[ "$HTTP_STATUS" = "200" ] && [ "$(json_field data)" = "true" ] \
    && test_pass "Baseline session valid" \
    || test_fail "Baseline session valid" "$(_ctx)"

# ── Initial read storm ───────────────────────────────────────────────────────
read_storm() {
    local label="$1" n="$2" jf i
    jf="$(mktemp /tmp/wg_read.XXXXXX)"
    for i in $(seq 1 "$n"); do
        if [ $((i % 2)) -eq 0 ]; then
            printf 'GET%s/api/health%s\n' "$TAB" "$TAB"
        else
            printf 'GET%s/api/getConfigurations%s\n' "$TAB" "$TAB"
        fi
    done > "$jf"
    parallel_jobs "$label" http "$jf"
    rm -f "$jf"
}
read_storm "Initial read storm" "$STRESS_READ_STORM"

# Abort churn when auth cannot be restored or the dashboard stays down.
_stress_abort_churn() {
    local label="$1"
    wait_for_dashboard "${label} recovery" 8 5 || true
    if ! check_session 2>/dev/null && ! refresh_session 2>/dev/null; then
        test_fail "${label} abort" "session lost and re-authentication failed"
        _churn_abort=1
        return 1
    fi
    if ! dashboard_reachable; then
        test_fail "${label} abort" "dashboard unreachable while session invalid"
        _churn_abort=1
        return 1
    fi
    return 0
}
# ── Config churn ─────────────────────────────────────────────────────────────
_churn_abort=0
for r in $(seq 1 "$STRESS_CHURN_ROUNDS"); do
    if ! require_dashboard "Churn [$r] preflight"; then
        _churn_abort=1
        break
    fi
    round_cfgs=()
    churn_create_ok=0
    for i in $(seq 1 "$STRESS_CHURN_CONFIGS"); do
        round_cfgs+=("SS_${TS}_${r}_${i}")
    done

    # Wave 1: parallel config creates (logical success required).
    jf="$(mktemp /tmp/wg_churncreate.XXXXXX)"; : > "$jf"
    for i in $(seq 1 "$STRESS_CHURN_CONFIGS"); do
        cfg="${round_cfgs[$((i - 1))]}"
        addr="10.$((100 + r)).$((i)).1/24"
        port=$((53000 + r * 50 + i))
        printf 'POST%s/api/addConfiguration%s{"ConfigurationName":"%s","Address":"%s","ListenPort":%s,"PrivateKey":"","Protocol":"wg"}\n' \
            "$TAB" "$TAB" "$cfg" "$addr" "$port" >> "$jf"
    done
    if parallel_jobs "Churn [$r] parallel create configs" status "$jf"; then
        churn_create_ok=1
        for cfg in "${round_cfgs[@]}"; do
            track_config "$cfg"
        done
    else
        pj_rc=$?
        if [ "$pj_rc" -eq 2 ]; then
            _stress_abort_churn "Churn [$r]"
            break
        fi
        if ! check_session 2>/dev/null && ! refresh_session 2>/dev/null; then
            _stress_abort_churn "Churn [$r]"
            break
        fi
    fi
    rm -f "$jf"

    if [ "$churn_create_ok" = "1" ]; then
        # Wave 2: parallel bulk peer adds (only after all creates succeeded).
        jf="$(mktemp /tmp/wg_churnbulk.XXXXXX)"; : > "$jf"
        for cfg in "${round_cfgs[@]}"; do
            printf 'POST%s/api/addPeers/%s%s{"bulkAdd":true,"bulkAddAmount":%s,"preshared_key_bulkAdd":false}\n' \
                "$TAB" "$cfg" "$TAB" "$STRESS_PEERS_PER_CONFIG" >> "$jf"
        done
        parallel_jobs "Churn [$r] parallel bulk add peers — ${STRESS_PEERS_PER_CONFIG}/cfg" status "$jf"
        rm -f "$jf"
        sleep "$STRESS_SETTLE_SEC"

        # Parallel config-info reads across this round's configs.
        jf="$(mktemp /tmp/wg_churnread.XXXXXX)"
        : > "$jf"
        for pass in 1 2 3 4 5; do
            for cfg in "${round_cfgs[@]}"; do
                printf 'GET%s/api/getWireguardConfigurationInfo?configurationName=%s%s\n' "$TAB" "$cfg" "$TAB" >> "$jf"
            done
        done
        if ! parallel_jobs "Churn [$r] parallel config info reads" http "$jf"; then
            if ! wait_for_dashboard "Churn [$r] recovery after config-info reads"; then
                test_fail "Churn [$r] abort" "dashboard did not recover after config-info storm"
                _churn_abort=1
                rm -f "$jf"
                break
            fi
        fi
        rm -f "$jf"

        rate_reserve 1   # sequential list below; parallel waves reserve their own budget
        api GET "/api/getConfigurations"
        if assert_ok "Churn [$r] list configurations under load"; then
            assert_field_present "Churn [$r] configurations include data" "data"
        fi

        jf="$(mktemp /tmp/wg_churndel.XXXXXX)"; : > "$jf"
        for cfg in "${round_cfgs[@]}"; do
            printf 'POST%s/api/deleteConfiguration%s{"Name":"%s"}\n' "$TAB" "$TAB" "$cfg" >> "$jf"
        done
        if parallel_jobs "Churn [$r] parallel delete configs" status "$jf"; then
            for cfg in "${round_cfgs[@]}"; do
                untrack_config "$cfg"
            done
            wait_for_dashboard "Churn [$r] post-delete" 4 5 || true
            refresh_session 2>/dev/null || true
            sleep "$STRESS_SETTLE_SEC"
        else
            pj_rc=$?
            if [ "$pj_rc" -eq 2 ]; then
                _stress_abort_churn "Churn [$r]"
                rm -f "$jf"
                break
            fi
            if ! check_session 2>/dev/null && ! refresh_session 2>/dev/null; then
                _stress_abort_churn "Churn [$r]"
                rm -f "$jf"
                break
            fi
        fi
        rm -f "$jf"
    fi
done
if [ "$_churn_abort" = "1" ]; then
    echo "[stress] config churn aborted early — attempting dashboard recovery before later storms..."
    wait_for_dashboard "Post-churn recovery" || true
fi

# ── Safe POST storm ──────────────────────────────────────────────────────────
# refreshPublicKeys is idempotent and touches no shared peer state; hammering it
# exercises the POST/CSRF path + write locks without mutating user configs.
jf="$(mktemp /tmp/wg_poststorm.XXXXXX)"
gen_repeat "$STRESS_POST_STORM" POST "/api/refreshPublicKeys" "{}" > "$jf"
parallel_jobs "Safe POST storm" http "$jf"
rm -f "$jf"

# ── Peer schedule-jobs stress ────────────────────────────────────────────────
# Hammer the peer-jobs API (savePeerScheduleJob / getPeerScheduleJobLogs /
# deletePeerScheduleJob) concurrently on an isolated config.  Jobs are
# deliberately non-triggering (date job with operator lgt vs a far-future date),
# so the live runJob scheduler iterating them every 15s adds read load without
# mutating peer state mid-storm.  Save/delete are logical mutations (status=true
# required); log reads assert HTTP-200 robustness.
jcfg="SS_job_${TS}"
rate_reserve $((STRESS_JOBS_PEERS + 6))
if require_dashboard "Peer-jobs preflight"; then
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${jcfg}\",\"Address\":\"10.91.0.1/24\",\"ListenPort\":54500,\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    if assert_ok "Peer-jobs stress config ${jcfg} — ${STRESS_JOBS_PEERS} peers"; then
    track_config "$jcfg"
    api POST "/api/addPeers/${jcfg}" \
        "{\"bulkAdd\":true,\"bulkAddAmount\":${STRESS_JOBS_PEERS},\"preshared_key_bulkAdd\":false}" >/dev/null
    sleep 2
    api GET "/api/getWireguardConfigurationInfo?configurationName=${jcfg}"
    job_peer_keys=()
    while IFS= read -r line; do
        [ -n "$line" ] && job_peer_keys+=("$line")
    done < <(all_peer_ids)

    if [ "${#job_peer_keys[@]}" -gt 0 ]; then
        for jr in $(seq 1 "$STRESS_JOBS_ROUNDS"); do
            # Parallel create — one fresh (non-triggering) job per peer.
            jf="$(mktemp /tmp/wg_jobsave.XXXXXX)"; : > "$jf"
            for k in "${job_peer_keys[@]}"; do
                printf 'POST%s/api/savePeerScheduleJob/%s{"Job":{"Configuration":"%s","Peer":"%s","Field":"date","Operator":"lgt","Action":"restrict","Value":"2099-12-31 23:59:59"}}\n' \
                    "$TAB" "$TAB" "$jcfg" "$k" >> "$jf"
            done
            parallel_jobs "Peer-jobs round $jr parallel create jobs" status "$jf"
            rm -f "$jf"

            # Parallel job-log reads (requestAll=false — recent slice; full-table dumps
            # exceed curl max-time once rounds×peers reaches hammer scale).
            if [ -z "${STRESS_JOBS_LOG_ONLY_ROUND:-}" ] || [ "$jr" = "$STRESS_JOBS_LOG_ONLY_ROUND" ]; then
                _stress_wait_job_logs "$jcfg" || true
                parallel_jobs_log_reads "Peer-jobs round $jr parallel log reads" "$jcfg"
            fi
        done

        # Delete every job created above, concurrently.  The delete route only
        # requires that the supplied peer exists (deleteJob keys off JobID), so a
        # single anchor peer drives all deletes.
        api GET "/api/getWireguardConfigurationInfo?configurationName=${jcfg}"
        job_ids=()
        while IFS= read -r line; do
            [ -n "$line" ] && job_ids+=("$line")
        done < <(all_job_ids | sort -u)
        if [ "${#job_ids[@]}" -gt 0 ]; then
            anchor_key="${job_peer_keys[0]}"
            jf="$(mktemp /tmp/wg_jobdel.XXXXXX)"; : > "$jf"
            for jid in "${job_ids[@]}"; do
                printf 'POST%s/api/deletePeerScheduleJob/%s{"Job":{"Configuration":"%s","Peer":"%s","JobID":"%s"}}\n' \
                    "$TAB" "$TAB" "$jcfg" "$anchor_key" "$jid" >> "$jf"
            done
            parallel_jobs "Peer-jobs parallel delete — ${#job_ids[@]} jobs" status "$jf"
            rm -f "$jf"
        else
            test_fail "Peer-jobs stress delete" "no JobIDs resolved on ${jcfg}"
        fi
    else
        test_fail "Peer-jobs stress" "no peers resolved on ${jcfg}"
    fi

    delete_config "$jcfg"
    fi
fi

# ── traffic-weir stress ──────────────────────────────────────────────────────
if traffic_weir_available; then
    rate_reserve 25   # weir setup: create/add/info/warm-up + per-round nukes
    # Keep this name short: traffic-weir's upload shaper creates an IFB device
    # named "ifb-<iface>", and Linux caps interface names at 15 chars — so the
    # config name must be <= 11 chars for the IFB device to be creatable.
    weir_cfg="sw${TS}"
    weir_port=$((54000))
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${weir_cfg}\",\"Address\":\"10.90.0.1/24\",\"ListenPort\":${weir_port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    if assert_ok "traffic-weir stress config ${weir_cfg} (${STRESS_WEIR_PEERS} peers)"; then
        track_config "$weir_cfg"
        api POST "/api/addPeers/${weir_cfg}" \
            "{\"bulkAdd\":true,\"bulkAddAmount\":${STRESS_WEIR_PEERS},\"preshared_key_bulkAdd\":false}" >/dev/null
        sleep 2
        # A freshly-created config is already "up" (its device exists), so we
        # only toggle UP when it reports down — toggling an up config would tear
        # the device down and break the shapers.
        api GET "/api/getWireguardConfigurationInfo?configurationName=${weir_cfg}"
        if [ "$(json_field Status)" != "true" ]; then
            api GET "/api/toggleConfiguration/?configurationName=${weir_cfg}" >/dev/null
            sleep 2
            api GET "/api/getWireguardConfigurationInfo?configurationName=${weir_cfg}"
        fi
        weir_keys=()
        while IFS= read -r line; do
            [ -n "$line" ] && weir_keys+=("$line")
        done < <(all_peer_ids)

        # Warm up the interface's root qdisc with one sequential shaper (with
        # retry) before the parallel storms, so concurrent sets contend only on
        # class creation rather than racing to initialise the root qdisc.
        weir_ready=0
        if [ "${#weir_keys[@]}" -gt 0 ]; then
            for attempt in 1 2 3 4 5; do
                api POST "/api/set_peer_rate_limit" \
                    "{\"interface\":\"${weir_cfg}\",\"peer_key\":\"${weir_keys[0]}\",\"upload_rate\":5,\"download_rate\":10,\"scheduler_type\":\"htb\"}"
                if [ "$(json_status)" = "true" ]; then
                    weir_ready=1
                    api POST "/api/remove_peer_rate_limit" \
                        "{\"interface\":\"${weir_cfg}\",\"peer_key\":\"${weir_keys[0]}\"}" >/dev/null
                    break
                fi
                sleep 1
            done
        fi

        if [ "${#weir_keys[@]}" -gt 0 ] && [ "$weir_ready" = "1" ]; then
            for wr in $(seq 1 "$STRESS_WEIR_ROUNDS"); do
                # Batch set rate limits — one traffic-weir -batch subprocess per
                # interface instead of N concurrent single-peer spawns that race
                # on tc root qdisc / IFB setup.
                peers_json=""
                for k in "${weir_keys[@]}"; do
                    if [ -n "$peers_json" ]; then peers_json+=","; fi
                    peers_json+="{\"peer_key\":\"${k}\",\"upload_rate\":5,\"download_rate\":10,\"scheduler_type\":\"htb\"}"
                done
                weir_total="${#weir_keys[@]}"
                api POST "/api/set_peer_rate_limits_batch" \
                    "{\"interface\":\"${weir_cfg}\",\"peers\":[${peers_json}]}"
                if [ "$(json_status)" = "true" ]; then
                    test_pass "Weir round $wr batch set rate limits (${weir_total}/${weir_total} = 100%)"
                else
                    test_fail "Weir round $wr batch set rate limits" \
                        "0/${weir_total} succeeded (expected ${weir_total}); see test-results/logs/stress.log"
                fi

                # Parallel rate-limit reads (HTTP-200 robustness).
                jf="$(mktemp /tmp/wg_weirget.XXXXXX)"; : > "$jf"
                for pass in 1 2 3 4 5 6; do
                    for k in "${weir_keys[@]}"; do
                        printf 'GET%s/api/get_peer_rate_limit?interface=%s&peer_key=%s%s\n' \
                            "$TAB" "$weir_cfg" "$(urlenc "$k")" "$TAB" >> "$jf"
                    done
                done
                parallel_jobs "Weir round $wr parallel rate-limit reads" http "$jf"
                rm -f "$jf"

                # Batch remove rate limits — one traffic-weir -batch subprocess.
                rm_peers_json=""
                for k in "${weir_keys[@]}"; do
                    if [ -n "$rm_peers_json" ]; then rm_peers_json+=","; fi
                    rm_peers_json+="{\"peer_key\":\"${k}\"}"
                done
                api POST "/api/remove_peer_rate_limits_batch" \
                    "{\"interface\":\"${weir_cfg}\",\"peers\":[${rm_peers_json}]}"
                if [ "$(json_status)" = "true" ]; then
                    test_pass "Weir round $wr batch remove rate limits (${weir_total}/${weir_total} = 100%)"
                else
                    test_fail "Weir round $wr batch remove rate limits" \
                        "batch remove failed; see test-results/logs/stress.log"
                fi

                api POST "/api/nuke_interface" "{\"interface\":\"${weir_cfg}\"}"
                assert_well_formed "Weir round $wr nuke interface"
            done
        elif [ "${#weir_keys[@]}" -eq 0 ]; then
            test_fail "traffic-weir stress" "no peers resolved on ${weir_cfg}"
        else
            test_fail "traffic-weir stress" "interface ${weir_cfg} not shapeable in this environment"
        fi

        delete_config "$weir_cfg"
        assert_ok "traffic-weir stress cleanup delete ${weir_cfg}" 2>/dev/null || true
    fi
else
    test_fail "traffic-weir stress" "traffic-weir binary not present in ${WIREGATE_CONTAINER}"
fi

# ── wg-tcp-tunnel stress ─────────────────────────────────────────────────────
tunnel_cfgs=()
rate_reserve $((STRESS_TUNNEL_CONFIGS * 2 + 2))   # tunnel config create + delete
for i in $(seq 1 "$STRESS_TUNNEL_CONFIGS"); do
    cfg="SS_tun_${TS}_${i}"
    port=$((55000 + i))
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${cfg}\",\"Address\":\"10.95.${i}.1/24\",\"ListenPort\":${port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}" >/dev/null
    if [ "$(json_status)" = "true" ]; then
        track_config "$cfg"
        tunnel_cfgs+=("$cfg")
    fi
done
if [ "${#tunnel_cfgs[@]}" -gt 0 ]; then
    test_pass "wg-tcp-tunnel stress configs — ${#tunnel_cfgs[@]}"
    tunnel_deadline=$((SECONDS + ${STRESS_TUNNEL_TIMEOUT:-600}))
    for tr in $(seq 1 "$STRESS_TUNNEL_ROUNDS"); do
        if [ "${stress_abort:-0}" = 1 ]; then
            break
        fi
        if [ "$SECONDS" -ge "$tunnel_deadline" ]; then
            stress_abort=1
            wg_capture_forensics "tunnel-phase-timeout"
            test_fail "wg-tcp-tunnel stress" "phase exceeded ${STRESS_TUNNEL_TIMEOUT:-600}s ($(wg_container_liveness))"
            break
        fi
        jf="$(mktemp /tmp/wg_tun.XXXXXX)"; : > "$jf"
        ti=0
        for cfg in "${tunnel_cfgs[@]}"; do
            ti=$((ti + 1)); tport=$((4443 + ti))
            printf 'POST%s/api/wgtcptunnel/enable/%s%s{"tunnel_port":"%s"}\n' "$TAB" "$cfg" "$TAB" "$tport" >> "$jf"
            printf 'GET%s/api/wgtcptunnel/status%s\n' "$TAB" "$TAB" >> "$jf"
            printf 'GET%s/api/wgtcptunnel/routes%s\n' "$TAB" "$TAB" >> "$jf"
            printf 'POST%s/api/wgtcptunnel/disable/%s%s{}\n' "$TAB" "$cfg" "$TAB" >> "$jf"
        done
        parallel_jobs "Tunnel round $tr parallel enable/status/disable" http "$jf"
        rm -f "$jf"
    done

    if [ "${stress_abort:-0}" != 1 ]; then
        jf="$(mktemp /tmp/wg_tunstorm.XXXXXX)"; : > "$jf"
        half=$(( STRESS_READ_STORM / 2 )); [ "$half" -lt 2 ] && half=2
        gen_repeat "$half" GET "/api/wgtcptunnel/status" "" >> "$jf"
        gen_repeat "$half" GET "/api/wgtcptunnel/routes" "" >> "$jf"
        parallel_jobs "Tunnel parallel status/routes storm" http "$jf"
        rm -f "$jf"
    fi

    if [ "${stress_abort:-0}" != 1 ]; then
        for cfg in "${tunnel_cfgs[@]}"; do delete_config "$cfg"; done
        test_pass "wg-tcp-tunnel stress cleanup — ${#tunnel_cfgs[@]} configs"
    fi
else
    test_skip "wg-tcp-tunnel stress" "could not create tunnel test configs"
fi

# ── Pool stress ──────────────────────────────────────────────────────────────
pool_endpoints=(
    "threadPool/bulkPeerStatus" "threadPool/bulkRedisOps"
    "threadPool/bulkFileOps" "threadPool/bulkWgCommands"
    "processPool/bulkPeerProcessing" "processPool/bulkPeerValidation"
    "processPool/bulkPeerEncryption" "processPool/bulkUsageAnalysis"
    "processPool/bulkQrGeneration" "processPool/performanceTest"
)
if [ "${stress_abort:-0}" != 1 ]; then
    for ep in "${pool_endpoints[@]}"; do
        jf="$(mktemp /tmp/wg_pool.XXXXXX)"
        gen_repeat "$STRESS_CONCURRENCY" POST "/api/${ep}" "{}" > "$jf"
        parallel_jobs "Pool stress POST /${ep}" http "$jf"
        rm -f "$jf"
    done
fi

# ── Post-stress recovery (strict) ────────────────────────────────────────────
if [ "${stress_abort:-0}" = 1 ]; then
    _frozen="$(wg_container_liveness)"
    test_fail "Post-stress health endpoint" "dashboard frozen earlier in suite (${_frozen})"
    test_fail "Post-stress session still valid" "skipped: dashboard frozen (${_frozen})"
    test_fail "Post-stress create configuration" "skipped: dashboard frozen (${_frozen})"
    finish_suite "Stress / Load"
    exit 1
fi
read_storm "Post-churn read storm" "$STRESS_READ_STORM"

rate_reserve 6   # recovery: health + session + create + delete
api GET "/api/health"
if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
    test_pass "Post-stress health endpoint"
else
    test_fail "Post-stress health endpoint" "$(_ctx)"
fi

if check_session; then
    test_pass "Post-stress session still valid"
else
    test_fail "Post-stress session still valid" "session lost after load"
fi

recover_cfg="SS_recover_${TS}"
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${recover_cfg}\",\"Address\":\"10.99.0.1/24\",\"ListenPort\":56000,\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if assert_ok "Post-stress create configuration"; then
    track_config "$recover_cfg"
    api POST "/api/deleteConfiguration" "{\"Name\":\"${recover_cfg}\"}"
    if assert_ok "Post-stress delete configuration"; then
        untrack_config "$recover_cfg"
    fi
fi

finish_suite "Stress / Load"
exit $?
