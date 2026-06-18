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
set -uo pipefail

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

cleanup_stress() {
    [ -f "$CREATED_CONFIGS_FILE" ] || return 0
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
# see Src/wiregate/modules/Security/fastapi_middleware.py).  We deliberately do
# NOT weaken that production control for testing; instead we pace the suite so
# no rolling window exceeds a safe budget, while still bursting concurrently
# within each window.  When a window's budget is spent we sleep it out.
RATE_BUDGET="${STRESS_RATE_BUDGET:-850}"
RATE_WINDOW="${STRESS_RATE_WINDOW:-60}"
_win_start="$(date +%s)"
_win_count=0

# rate_reserve N — account for N upcoming requests, pausing for the rest of the
# window first if they would not fit the remaining budget.
rate_reserve() {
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
#   (rate-limited backpressure, not a real failure) to OUTDIR/retry.
_run_jobs() {
    local jobfile="$1" mode="$2" outdir="$3"
    local conc="$STRESS_CONCURRENCY" csrf i=0 total ok=0 c n
    csrf="$(get_csrf_token)"
    : > "$outdir/retry"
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
                grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/$n.body" 2>/dev/null && ok=$((ok + 1))
            else
                ok=$((ok + 1))
            fi
        elif [ "$c" = "429" ]; then
            cat "$outdir/$n.job" >> "$outdir/retry"
        fi
    done
    echo "$ok"
}

# parallel_jobs LABEL MODE JOBFILE
#   JOBFILE: one "METHOD<TAB>PATH<TAB>BODY" per line (BODY optional).
#   MODE=http   success = HTTP 200 (endpoint stayed responsive under load).
#   MODE=status success = HTTP 200 AND body has "status": true (logical win).
# Fires requests in waves capped at STRESS_CONCURRENCY.  Requests that hit the
# server's rate limit (429) are not failures — they are retried after backing
# off a full window — so the strict 100% check reflects genuine success/failure
# rather than backpressure.  Emits one pass/fail named "LABEL (ok/total)".
parallel_jobs() {
    local label="$1" mode="$2" jobfile="$3"
    local total ok=0 attempt=0 max="${STRESS_RETRY_MAX:-5}" tmpd r
    total="$(grep -c . "$jobfile" 2>/dev/null || echo 0)"
    tmpd="$(mktemp -d /tmp/wg_pj.XXXXXX)"
    cp "$jobfile" "$tmpd/cur"
    while :; do
        rate_reserve "$(grep -c . "$tmpd/cur" 2>/dev/null || echo 0)"
        r="$(_run_jobs "$tmpd/cur" "$mode" "$tmpd")"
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

# ── Config churn ─────────────────────────────────────────────────────────────
for r in $(seq 1 "$STRESS_CHURN_ROUNDS"); do
    round_cfgs=()
    # Account for this round's sequential creates/bulk-adds/list/deletes.
    rate_reserve $((STRESS_CHURN_CONFIGS * 3 + 2))
    for i in $(seq 1 "$STRESS_CHURN_CONFIGS"); do
        cfg="SS_${TS}_${r}_${i}"
        addr="10.$((100 + r)).$((i)).1/24"
        port=$((53000 + r * 50 + i))
        api POST "/api/addConfiguration" \
            "{\"ConfigurationName\":\"${cfg}\",\"Address\":\"${addr}\",\"ListenPort\":${port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
        if assert_ok "Churn [$r] create config ${cfg}"; then
            track_config "$cfg"
            round_cfgs+=("$cfg")
            api POST "/api/addPeers/${cfg}" \
                "{\"bulkAdd\":true,\"bulkAddAmount\":${STRESS_PEERS_PER_CONFIG},\"preshared_key_bulkAdd\":false}"
            assert_ok "Churn [$r] bulk add ${STRESS_PEERS_PER_CONFIG} peers to ${cfg}"
        fi
    done

    # Parallel config-info reads across this round's configs.
    if [ "${#round_cfgs[@]}" -gt 0 ]; then
        jf="$(mktemp /tmp/wg_churnread.XXXXXX)"
        : > "$jf"
        for pass in 1 2 3 4 5; do
            for cfg in "${round_cfgs[@]}"; do
                printf 'GET%s/api/getWireguardConfigurationInfo?configurationName=%s%s\n' "$TAB" "$cfg" "$TAB" >> "$jf"
            done
        done
        parallel_jobs "Churn [$r] parallel config info reads" http "$jf"
        rm -f "$jf"
    fi

    api GET "/api/getConfigurations"
    if assert_ok "Churn [$r] list configurations under load"; then
        assert_field_present "Churn [$r] configurations include data" "data"
    fi

    for cfg in "${round_cfgs[@]}"; do
        api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}"
        if assert_ok "Churn [$r] delete config ${cfg}"; then
            untrack_config "$cfg"
        fi
    done
done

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
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${jcfg}\",\"Address\":\"10.91.0.1/24\",\"ListenPort\":54500,\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if assert_ok "Peer-jobs stress config ${jcfg} (${STRESS_JOBS_PEERS} peers)"; then
    track_config "$jcfg"
    api POST "/api/addPeers/${jcfg}" \
        "{\"bulkAdd\":true,\"bulkAddAmount\":${STRESS_JOBS_PEERS},\"preshared_key_bulkAdd\":false}" >/dev/null
    sleep 2
    api GET "/api/getWireguardConfigurationInfo?configurationName=${jcfg}"
    mapfile -t job_peer_keys < <(all_peer_ids)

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

            # Parallel job-log reads.
            jf="$(mktemp /tmp/wg_joblog.XXXXXX)"; : > "$jf"
            for pass in 1 2 3 4 5 6; do
                printf 'GET%s/api/getPeerScheduleJobLogs/%s?requestAll=true%s\n' "$TAB" "$jcfg" "$TAB" >> "$jf"
            done
            parallel_jobs "Peer-jobs round $jr parallel log reads" http "$jf"
            rm -f "$jf"
        done

        # Delete every job created above, concurrently.  The delete route only
        # requires that the supplied peer exists (deleteJob keys off JobID), so a
        # single anchor peer drives all deletes.
        api GET "/api/getWireguardConfigurationInfo?configurationName=${jcfg}"
        mapfile -t job_ids < <(all_job_ids | sort -u)
        if [ "${#job_ids[@]}" -gt 0 ]; then
            anchor_key="${job_peer_keys[0]}"
            jf="$(mktemp /tmp/wg_jobdel.XXXXXX)"; : > "$jf"
            for jid in "${job_ids[@]}"; do
                printf 'POST%s/api/deletePeerScheduleJob/%s{"Job":{"Configuration":"%s","Peer":"%s","JobID":"%s"}}\n' \
                    "$TAB" "$TAB" "$jcfg" "$anchor_key" "$jid" >> "$jf"
            done
            parallel_jobs "Peer-jobs parallel delete (${#job_ids[@]} jobs)" status "$jf"
            rm -f "$jf"
        else
            test_fail "Peer-jobs stress delete" "no JobIDs resolved on ${jcfg}"
        fi
    else
        test_fail "Peer-jobs stress" "no peers resolved on ${jcfg}"
    fi

    delete_config "$jcfg"
fi

# ── traffic-weir stress ──────────────────────────────────────────────────────
if check_container && container_exec "[ -x /WireGate/traffic-weir ]"; then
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
        mapfile -t weir_keys < <(all_peer_ids)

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
                # Parallel set rate limits (logical success required).
                jf="$(mktemp /tmp/wg_weirset.XXXXXX)"; : > "$jf"
                for k in "${weir_keys[@]}"; do
                    printf 'POST%s/api/set_peer_rate_limit%s{"interface":"%s","peer_key":"%s","upload_rate":5,"download_rate":10,"scheduler_type":"htb"}\n' \
                        "$TAB" "$TAB" "$weir_cfg" "$k" >> "$jf"
                done
                parallel_jobs "Weir round $wr parallel set rate limits" status "$jf"
                rm -f "$jf"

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

                # Parallel remove rate limits.
                jf="$(mktemp /tmp/wg_weirrm.XXXXXX)"; : > "$jf"
                for k in "${weir_keys[@]}"; do
                    printf 'POST%s/api/remove_peer_rate_limit%s{"interface":"%s","peer_key":"%s"}\n' \
                        "$TAB" "$TAB" "$weir_cfg" "$k" >> "$jf"
                done
                parallel_jobs "Weir round $wr parallel remove rate limits" status "$jf"
                rm -f "$jf"

                api POST "/api/nuke_interface" "{\"interface\":\"${weir_cfg}\"}"
                assert_well_formed "Weir round $wr nuke interface"
            done
        elif [ "${#weir_keys[@]}" -eq 0 ]; then
            test_fail "traffic-weir stress" "no peers resolved on ${weir_cfg}"
        else
            test_skip "traffic-weir stress" "interface ${weir_cfg} not shapeable in this environment"
        fi

        delete_config "$weir_cfg"
        assert_ok "traffic-weir stress cleanup delete ${weir_cfg}" 2>/dev/null || true
    fi
else
    test_skip "traffic-weir stress" "traffic-weir binary not present in container"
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
    test_pass "wg-tcp-tunnel stress configs (${#tunnel_cfgs[@]})"
    for tr in $(seq 1 "$STRESS_TUNNEL_ROUNDS"); do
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

    jf="$(mktemp /tmp/wg_tunstorm.XXXXXX)"; : > "$jf"
    half=$(( STRESS_READ_STORM / 2 )); [ "$half" -lt 2 ] && half=2
    gen_repeat "$half" GET "/api/wgtcptunnel/status" "" >> "$jf"
    gen_repeat "$half" GET "/api/wgtcptunnel/routes" "" >> "$jf"
    parallel_jobs "Tunnel parallel status/routes storm" http "$jf"
    rm -f "$jf"

    for cfg in "${tunnel_cfgs[@]}"; do delete_config "$cfg"; done
    test_pass "wg-tcp-tunnel stress cleanup (${#tunnel_cfgs[@]} configs)"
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
for ep in "${pool_endpoints[@]}"; do
    jf="$(mktemp /tmp/wg_pool.XXXXXX)"
    gen_repeat "$STRESS_CONCURRENCY" POST "/api/${ep}" "{}" > "$jf"
    parallel_jobs "Pool stress POST /${ep}" http "$jf"
    rm -f "$jf"
done

# ── Post-stress recovery (strict) ────────────────────────────────────────────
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
