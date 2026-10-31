#!/bin/bash
# Mesh stress / load suite — concurrent storms against the WireGate mesh API.
#
# Opt-in (heavy): run via `WG_RUN_MESH_STRESS=1 scripts/tests/run_all_tests.sh`, or
# standalone against an already-running stack:
#   TEST_APP_URL=https://127.0.0.1:6060 NO_LIFECYCLE=1 bash scripts/tests/test_mesh_stress.sh
#
# Cross-node checks require the optional compose profile:
#   COMPOSE_PROFILES=mesh docker compose -f docker-compose.yml -f docker-compose.test.yml up -d
#
# Strict criteria: every storm must hit 100% success (HTTP 200; status:true for
# logical mutations).  All work uses isolated MS_* configurations and meshes torn
# down via an EXIT trap — shared zone configs are never touched.
#
# Tunables (defaults ≈ 2–5 min on a typical dev stack):
#   MESH_STRESS_NODES=20          MS_* configs created; all registered in one mesh
#   MESH_CHURN_ROUNDS=4           remove/re-add node churn rounds (full interconnect restored each round)
#   MESH_CHURN_BATCH=4            nodes removed then re-added per churn round (batch indices advance each round)
#   MESH_STRESS_CONCURRENCY=20    max in-flight curls per wave
#   MESH_READ_STORM=120           concurrent mesh read requests per storm
#   MESH_CONNECT_STORM=60         concurrent connection/bulk POSTs per storm
#   MESH_SYNC_ROUNDS=2            preview + apply sync rounds per mesh
# Churn indexing: round r removes MESH_CFGS[(r-1)*batch .. (r-1)*batch+batch-1].
# Default 4 rounds × 4 nodes = 16 distinct nodes cycled after initial full-mesh seed (20 nodes → indices 0–15).
# Full interconnect: every node pair is connected via POST .../connections/bulk
# (n nodes → n×(n−1)/2 connections; 20 nodes → 190 connections).
#   MESH_RATE_BUDGET=850          client-side pacing (0 disables; auto-off in TESTING_MODE)
#   MESH_RECOVER_TRIES=12         health polls when dashboard drops mid-storm
#   MESH_RECOVER_WAIT=15          seconds between recovery polls
#   MESH_SETTLE_SEC=2             pause after bulk mutations before read storms
#   MESH_TRAFFIC_VERIFY=1         after full interconnect: apply peers, bring configs up, probe paths
#   MESH_TRAFFIC_PAIRS=key        key|ring|all|<N> — paths to verify (key ≈ ring + cross diagonals)
#   MESH_TRAFFIC_TIMEOUT=15       reserved (API ping uses fixed count=2; settle uses MESH_TRAFFIC_SETTLE)
#   MESH_TRAFFIC_SETTLE=8         pause after interfaces up before probing (auto 12 when nodes≥16)
# Traffic proof: /api/ping/execute (source=src tunnel IP) + wg transfer byte delta on the
# peer; same-host mesh often cannot transit ICMP, so fresh wg handshake is the fallback.
#   MESH_BRINGUP_BATCH=4          configs toggled per bring-up batch (settle between batches)
#   MESH_BRINGUP_SETTLE=           pause between bring-up batches (defaults to MESH_TRAFFIC_SETTLE)
#   MESH_TOGGLE_GAP=2              pause after each toggle within a batch (auto when nodes≥16)
#
# Heavy hammer (commented reference — not defaults):
#   MESH_STRESS_NODES=50 MESH_READ_STORM=480 MESH_CONNECT_STORM=160 \
#   MESH_CHURN_ROUNDS=5 MESH_CHURN_BATCH=8 MESH_STRESS_CONCURRENCY=40 MESH_SYNC_ROUNDS=4 \
#   bash scripts/tests/test_mesh_stress.sh
set -uo pipefail

if [ -z "${BASH_VERSION:-}" ]; then
    echo "test_mesh_stress.sh requires bash (process substitution / arrays)" >&2
    exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "mesh_stress"

# ── Tunables ─────────────────────────────────────────────────────────────────
MESH_STRESS_NODES="${MESH_STRESS_NODES:-20}"
MESH_CHURN_ROUNDS="${MESH_CHURN_ROUNDS:-${MESH_STRESS_ROUNDS:-4}}"
MESH_CHURN_BATCH="${MESH_CHURN_BATCH:-4}"
MESH_STRESS_CONCURRENCY="${MESH_STRESS_CONCURRENCY:-20}"
MESH_READ_STORM="${MESH_READ_STORM:-120}"
MESH_CONNECT_STORM="${MESH_CONNECT_STORM:-60}"
MESH_SYNC_ROUNDS="${MESH_SYNC_ROUNDS:-2}"
MESH_RECOVER_TRIES="${MESH_RECOVER_TRIES:-12}"
MESH_RECOVER_WAIT="${MESH_RECOVER_WAIT:-15}"
MESH_SETTLE_SEC="${MESH_SETTLE_SEC:-2}"
MESH_TRAFFIC_VERIFY="${MESH_TRAFFIC_VERIFY:-1}"
MESH_TRAFFIC_PAIRS="${MESH_TRAFFIC_PAIRS:-key}"
MESH_TRAFFIC_TIMEOUT="${MESH_TRAFFIC_TIMEOUT:-15}"
MESH_BRINGUP_BATCH="${MESH_BRINGUP_BATCH:-4}"
_mesh_traffic_settle_default=8
if [ "$MESH_STRESS_NODES" -ge 16 ]; then
    _mesh_traffic_settle_default=12
fi
MESH_TRAFFIC_SETTLE="${MESH_TRAFFIC_SETTLE:-$_mesh_traffic_settle_default}"
MESH_BRINGUP_SETTLE="${MESH_BRINGUP_SETTLE:-$MESH_TRAFFIC_SETTLE}"
_mesh_toggle_gap_default=0
if [ "$MESH_STRESS_NODES" -ge 16 ]; then
    _mesh_toggle_gap_default=2
fi
MESH_TOGGLE_GAP="${MESH_TOGGLE_GAP:-$_mesh_toggle_gap_default}"

# Large meshes: cap parallel API load so churn does not starve bring-up / traffic probes.
if [ "$MESH_STRESS_NODES" -ge 16 ]; then
    if [ "$MESH_STRESS_CONCURRENCY" -gt 8 ]; then
        echo "[mesh-stress] scaling concurrency ${MESH_STRESS_CONCURRENCY} → 8 (${MESH_STRESS_NODES} nodes)"
        MESH_STRESS_CONCURRENCY=8
    fi
    if [ "$MESH_READ_STORM" -gt 80 ]; then
        echo "[mesh-stress] scaling read_storm ${MESH_READ_STORM} → 80 (${MESH_STRESS_NODES} nodes)"
        MESH_READ_STORM=80
    fi
    if [ "$MESH_CONNECT_STORM" -gt 40 ]; then
        echo "[mesh-stress] scaling connect_storm ${MESH_CONNECT_STORM} → 40 (${MESH_STRESS_NODES} nodes)"
        MESH_CONNECT_STORM=40
    fi
fi

TS="$(date +%s | cut -c6-)"
TAB="$(printf '\t')"
MESH_ID=""
MESH_CFGS=()

CREATED_CONFIGS_FILE="$(mktemp /tmp/wg_mesh_stress_cfgs.XXXXXX)"
MESH_IDS_FILE="$(mktemp /tmp/wg_mesh_stress_meshes.XXXXXX)"
: > "$CREATED_CONFIGS_FILE"
: > "$MESH_IDS_FILE"

track_config()   { printf '%s\n' "$1" >> "$CREATED_CONFIGS_FILE"; }
untrack_config() {
    [ -f "$CREATED_CONFIGS_FILE" ] || return 0
    grep -vxF "$1" "$CREATED_CONFIGS_FILE" > "${CREATED_CONFIGS_FILE}.t" 2>/dev/null || : > "${CREATED_CONFIGS_FILE}.t"
    mv "${CREATED_CONFIGS_FILE}.t" "$CREATED_CONFIGS_FILE"
}
track_mesh()     { printf '%s\n' "$1" >> "$MESH_IDS_FILE"; }
untrack_mesh()   {
    [ -f "$MESH_IDS_FILE" ] || return 0
    grep -vxF "$1" "$MESH_IDS_FILE" > "${MESH_IDS_FILE}.t" 2>/dev/null || : > "${MESH_IDS_FILE}.t"
    mv "${MESH_IDS_FILE}.t" "$MESH_IDS_FILE"
}

cleanup_mesh_stress() {
    local mid name
    if [ -f "$MESH_IDS_FILE" ]; then
        while IFS= read -r mid; do
            [ -n "$mid" ] || continue
            api DELETE "/api/mesh/${mid}" >/dev/null 2>&1 || true
        done < "$MESH_IDS_FILE"
    fi
    if [ -f "$CREATED_CONFIGS_FILE" ]; then
        while IFS= read -r name; do
            [ -n "$name" ] || continue
            api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1 || true
        done < "$CREATED_CONFIGS_FILE"
    fi
    rm -f "$CREATED_CONFIGS_FILE" "${CREATED_CONFIGS_FILE}.t" "$MESH_IDS_FILE" "${MESH_IDS_FILE}.t"
}
trap cleanup_mesh_stress EXIT

# ── Rate-limit pacer (mirrors test_stress.sh) ────────────────────────────────
if container_exec 'echo "${TESTING_MODE:-}"' 2>/dev/null | grep -qix 'true'; then
    RATE_BUDGET=0
elif [ "${MESH_RATE_BUDGET:-${STRESS_RATE_BUDGET:-}}" = "0" ]; then
    RATE_BUDGET=0
else
    RATE_BUDGET="${MESH_RATE_BUDGET:-${STRESS_RATE_BUDGET:-850}}"
fi
RATE_WINDOW="${MESH_RATE_WINDOW:-${STRESS_RATE_WINDOW:-60}}"
_win_start="$(date +%s)"
_win_count=0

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
            echo "[mesh-stress] rate window budget (${_win_count}/${RATE_BUDGET}); pausing ${waitfor}s..."
            sleep "$waitfor"
        fi
        _win_start="$(date +%s)"; _win_count=0
    fi
    _win_count=$((_win_count + n))
}

dashboard_reachable() {
    api GET "/api/health"
    [ "$HTTP_STATUS" = "200" ] \
        && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'
}

wait_for_dashboard() {
    local label="$1" tries="${2:-$MESH_RECOVER_TRIES}" wait="${3:-$MESH_RECOVER_WAIT}"
    local i=1
    dashboard_reachable && return 0
    while [ "$i" -le "$tries" ]; do
        echo "[mesh-stress] ${label}: dashboard unreachable; waiting ${wait}s (${i}/${tries})..."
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
    test_fail "$label" "dashboard unreachable after ${MESH_RECOVER_TRIES}x${MESH_RECOVER_WAIT}s recovery wait"
    return 1
}

# ── Concurrency engine (subset of test_stress.sh) ────────────────────────────
_run_jobs() {
    local jobfile="$1" mode="$2" outdir="$3"
    local conc="$MESH_STRESS_CONCURRENCY" csrf i=0 total ok=0 c n
    csrf="$(get_csrf_token)"
    mkdir -p "$outdir"
    : > "$outdir/retry"
    : > "$outdir/auth_retry"
    : > "$outdir/conn_retry"
    : > "$outdir/fail_retry"
    : > "$outdir/recovery.log"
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
                grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/$n.body" 2>/dev/null && ok=$((ok + 1)) \
                    || cat "$outdir/$n.job" >> "$outdir/fail_retry"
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
        wait_for_dashboard "auth retry" 6 5 >>"$outdir/recovery.log" 2>&1 || true
        refresh_session >>"$outdir/recovery.log" 2>&1 || true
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
            fi
        done < "$outdir/auth_retry"
    fi

    if [ -s "$outdir/conn_retry" ]; then
        wait_for_dashboard "connection retry" 8 5 >>"$outdir/recovery.log" 2>&1 || true
        refresh_session >>"$outdir/recovery.log" 2>&1 || true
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
        sleep "$MESH_SETTLE_SEC"
        refresh_session >>"$outdir/recovery.log" 2>&1 || true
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

    printf '%s' "$ok" > "$outdir/ok.count"
}

parallel_jobs() {
    local label="$1" mode="$2" jobfile="$3"
    local total ok=0 attempt=0 max="${MESH_RETRY_MAX:-5}" tmpd r
    total="$(grep -c . "$jobfile" 2>/dev/null || echo 0)"
    tmpd="$(mktemp -d /tmp/wg_mesh_pj.XXXXXX)"
    cp "$jobfile" "$tmpd/cur"
    while :; do
        rate_reserve "$(grep -c . "$tmpd/cur" 2>/dev/null || echo 0)"
        _run_jobs "$tmpd/cur" "$mode" "$tmpd"
        r="$(tr -d '[:space:]' < "$tmpd/ok.count" 2>/dev/null || echo 0)"
        case "$r" in ''|*[!0-9]*) r=0 ;; esac
        ok=$((ok + r))
        if [ ! -s "$tmpd/retry" ] || [ "$attempt" -ge "$max" ]; then
            break
        fi
        attempt=$((attempt + 1))
        echo "[mesh-stress] $(grep -c . "$tmpd/retry") rate-limited; backing off ${RATE_WINDOW}s (retry $attempt/$max)..."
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
        test_fail "$label" "0/$total succeeded — session lost; see test-results/logs/mesh_stress.log"
        return 2
    fi
    test_fail "$label" "$ok/$total succeeded (expected $total); see test-results/logs/mesh_stress.log"
    return 1
}

gen_repeat() {
    local n="$1" m="$2" path="$3" body="${4:-}" i
    for i in $(seq 1 "$n"); do printf '%s%s%s%s%s\n' "$m" "$TAB" "$path" "$TAB" "$body"; done
}

mesh_read_storm() {
    local label="$1" mesh_id="$2" n="$3" jf i
    jf="$(mktemp /tmp/wg_mesh_read.XXXXXX)"
    : > "$jf"
    for i in $(seq 1 "$n"); do
        case $((i % 5)) in
            0) printf 'GET%s/api/mesh/list%s\n' "$TAB" "$TAB" >> "$jf" ;;
            1) printf 'GET%s/api/mesh/configurations%s\n' "$TAB" "$TAB" >> "$jf" ;;
            2) printf 'GET%s/api/mesh/%s%s\n' "$TAB" "$mesh_id" "$TAB" >> "$jf" ;;
            3) printf 'GET%s/api/mesh/%s/preview%s\n' "$TAB" "$mesh_id" "$TAB" >> "$jf" ;;
            *) printf 'GET%s/api/mesh/%s/check-collisions%s\n' "$TAB" "$mesh_id" "$TAB" >> "$jf" ;;
        esac
    done
    parallel_jobs "$label" http "$jf"
    rm -f "$jf"
}

# Build JSON array of connection pairs for bulk endpoint (all pairs in NODES array).
mesh_bulk_connections_json() {
    local -n nodes_arr=$1
    local i j na nb body='{"connections":[' first=1
    for i in $(seq 0 $((${#nodes_arr[@]} - 2))); do
        for j in $(seq $((i + 1)) $((${#nodes_arr[@]} - 1))); do
            na="${nodes_arr[$i]}"; nb="${nodes_arr[$j]}"
            [ "$first" = "1" ] || body+=','
            first=0
            body+="{\"node_a_id\":\"${na}\",\"node_b_id\":\"${nb}\"}"
        done
    done
    body+="],\"generate_preshared_keys\":true}"
    printf '%s' "$body"
}

# Pair count for full interconnect: n×(n−1)/2.
mesh_full_pair_count() {
    local n="$1"
    echo $((n * (n - 1) / 2))
}

# JSON configurations array for mesh create.
mesh_configs_json() {
    local -n _cfgs=$1
    local i body='[' first=1
    for i in $(seq 0 $((${#_cfgs[@]} - 1))); do
        [ "$first" = "1" ] || body+=','
        first=0
        body+="\"${_cfgs[$i]}\""
    done
    body+=']'
    printf '%s' "$body"
}

# POST one bulk full-mesh interconnect for the given node list.
mesh_full_interconnect() {
    local label="$1" nodes_name="$2"
    local -n active_nodes="$nodes_name"
    local n pairs bulk_body jf
    n="${#active_nodes[@]}"
    if [ "$n" -lt 2 ]; then
        test_skip "$label" "need >=2 nodes for interconnect (got ${n})"
        return 0
    fi
    pairs="$(mesh_full_pair_count "$n")"
    bulk_body="$(mesh_bulk_connections_json "$nodes_name")"
    jf="$(mktemp /tmp/wg_mesh_fullix.XXXXXX)"
    printf 'POST%s/api/mesh/%s/connections/bulk%s%s\n' \
        "$TAB" "$MESH_ID" "$TAB" "$bulk_body" > "$jf"
    parallel_jobs "${label} (${n} nodes, ${pairs} pairs)" status "$jf"
    rm -f "$jf"
}

# Storm concurrent bulk full-mesh interconnect POSTs.
mesh_full_interconnect_storm() {
    local label="$1" nodes_name="$2"
    local -n active_nodes="$nodes_name"
    local n pairs bulk_body jf
    n="${#active_nodes[@]}"
    if [ "$n" -lt 2 ]; then
        test_skip "$label" "need >=2 nodes for interconnect storm (got ${n})"
        return 0
    fi
    pairs="$(mesh_full_pair_count "$n")"
    bulk_body="$(mesh_bulk_connections_json "$nodes_name")"
    jf="$(mktemp /tmp/wg_mesh_ixstorm.XXXXXX)"
    gen_repeat "$MESH_CONNECT_STORM" POST "/api/mesh/${MESH_ID}/connections/bulk" "$bulk_body" > "$jf"
    parallel_jobs "${label} (${n} nodes, ${pairs} pairs)" status "$jf"
    rm -f "$jf"
}

# Derive tunnel IP for MS_* node index (1-based), matching addConfiguration Address.
mesh_node_tunnel_ip() {
    local idx="$1"
    local oct sub
    oct=$((80 + (idx / 256)))
    sub=$((idx % 256))
    printf '10.%s.%s.1' "$oct" "$sub"
}

# Config name → 1-based index in MESH_CFGS.
mesh_cfg_index() {
    local name="$1" i
    for i in $(seq 0 $((${#MESH_CFGS[@]} - 1))); do
        [ "${MESH_CFGS[$i]}" = "$name" ] && { echo $((i + 1)); return 0; }
    done
    return 1
}

# Lookup interface public key for a mesh config (uses cached getConfigurations body).
mesh_node_pubkey() {
    local cfg="$1"
    printf '%s' "${MESH_CFG_CACHE:-}" | python3 -c "
import json, sys
name = sys.argv[1]
try:
    payload = json.load(sys.stdin)
except json.JSONDecodeError:
    sys.exit(0)
for entry in payload.get('data') or []:
    if entry.get('Name') == name:
        key = (entry.get('PublicKey') or '').strip()
        if key:
            print(key)
        break
" "$cfg"
}

mesh_cache_config_pubkeys() {
    api GET "/api/getConfigurations"
    MESH_CFG_CACHE="$HTTP_BODY"
}

mesh_toggle_config_up() {
    local cfg="$1"
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    if [ "$(json_field Status)" = "true" ]; then
        return 0
    fi
    api GET "/api/toggleConfiguration/?configurationName=${cfg}"
    [ "$HTTP_STATUS" = "200" ] && { [ "$(json_status)" = "true" ] || body_contains "already"; }
}

mesh_bring_configs_up() {
    local cfg up=0 fail=0 batch_size="$MESH_BRINGUP_BATCH"
    local -a batch=() failed_cfgs=()

    mesh_process_bringup_batch() {
        local c
        for c in "$@"; do
            if mesh_toggle_config_up "$c"; then
                :
            else
                failed_cfgs+=("$c")
            fi
            if [ "$MESH_TOGGLE_GAP" -gt 0 ]; then
                sleep "$MESH_TOGGLE_GAP"
            fi
        done
    }

    batch=()
    for cfg in "${MESH_CFGS[@]}"; do
        batch+=("$cfg")
        if [ "${#batch[@]}" -ge "$batch_size" ]; then
            mesh_process_bringup_batch "${batch[@]}"
            echo "[mesh-stress] bring-up batch (${#batch[@]} configs); settling ${MESH_BRINGUP_SETTLE}s..."
            sleep "$MESH_BRINGUP_SETTLE"
            batch=()
        fi
    done
    if [ "${#batch[@]}" -gt 0 ]; then
        mesh_process_bringup_batch "${batch[@]}"
        echo "[mesh-stress] bring-up final batch (${#batch[@]} configs); settling ${MESH_BRINGUP_SETTLE}s..."
        sleep "$MESH_BRINGUP_SETTLE"
    fi

    if [ "${#failed_cfgs[@]}" -gt 0 ]; then
        echo "[mesh-stress] ${#failed_cfgs[@]} toggle failure(s); recovery wait before retry..."
        wait_for_dashboard "bring-up retry" || true
        sleep "$MESH_TRAFFIC_SETTLE"
        for cfg in "${failed_cfgs[@]}"; do
            mesh_toggle_config_up "$cfg" || true
        done
        sleep "$MESH_TRAFFIC_SETTLE"
    fi

    up=0; fail=0; down_cfgs=()
    for cfg in "${MESH_CFGS[@]}"; do
        api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
        if [ "$(json_field Status)" = "true" ]; then
            up=$((up + 1))
        else
            down_cfgs+=("$cfg")
        fi
    done
    # A loaded host can take longer than one settle window to finish bringing
    # an interface up (wg-quick + iptables contention). Give the stragglers one
    # explicit recovery pass before declaring the bring-up failed.
    if [ "${#down_cfgs[@]}" -gt 0 ]; then
        echo "[mesh-stress] ${#down_cfgs[@]} config(s) still down; recovery retry..."
        wait_for_dashboard "bring-up recovery" || true
        sleep "$MESH_BRINGUP_SETTLE"
        for cfg in "${down_cfgs[@]}"; do
            mesh_toggle_config_up "$cfg" || true
            [ "$MESH_TOGGLE_GAP" -gt 0 ] && sleep "$MESH_TOGGLE_GAP"
        done
        sleep "$MESH_TRAFFIC_SETTLE"
        up=0; fail=0
        for cfg in "${MESH_CFGS[@]}"; do
            api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
            if [ "$(json_field Status)" = "true" ]; then
                up=$((up + 1))
            else
                fail=$((fail + 1))
            fi
        done
    fi
    if [ "$fail" -gt 0 ]; then
        test_fail "Mesh traffic bring-up" "${up}/${#MESH_CFGS[@]} interfaces up (${fail} still down after retry)"
        return 1
    fi
    test_pass "Mesh traffic bring-up (${up}/${#MESH_CFGS[@]} interfaces up)"
    return 0
}

# ICMP via dashboard API (icmplib inside the wiregate binary — no container python3).
# Binds source=src_ip so egress prefers the src tunnel interface when routing allows.
mesh_icmp_pair_ok() {
    local src_ip="$1" dst_ip="$2" alive recv
    api GET "/api/ping/execute?ipAddress=${dst_ip}&count=2&source=${src_ip}"
    [ "$HTTP_STATUS" = "200" ] || return 1
    [ "$(json_status)" = "true" ] || return 1
    alive="$(json_field is_alive)"
    recv="$(json_field package_received)"
    if [ "$alive" = "true" ]; then
        return 0
    fi
    [ -n "$recv" ] && [ "${recv%.*}" -gt 0 ] 2>/dev/null
}

# Sum of rx+tx bytes for a peer on iface (wg show transfer: pubkey\\treceived\\tsent).
mesh_wg_transfer_bytes() {
    local iface="$1" pubkey="$2" out
    out=$(container_exec "sudo wg show '${iface}' transfer 2>/dev/null | awk -F'\t' -v pub='${pubkey}' '
        \$1 == pub { print (\$2 + \$3); found=1 }
        END { if (!found) print 0 }'" ) || out=0
    out=$(printf '%s' "${out:-0}" | tr -cd '0-9')
    echo "${out:-0}"
}

# wg handshake freshness: latest-handshakes epoch > 0 and within max_age seconds.
# PyInstaller image has no python3 on PATH; use sudo wg + awk (wiregate NOPASSWD).
mesh_wg_handshake_ok() {
    local iface="$1" pubkey="$2" max_age="$3"
    container_exec "now=\$(date +%s); sudo wg show '${iface}' latest-handshakes 2>/dev/null | awk -F'\t' -v pub='${pubkey}' -v now=\"\$now\" -v max='${max_age}' '
        \$1 == pub && \$2 > 0 && (now - \$2) <= max { found=1 }
        END { exit found ? 0 : 1 }'"
}

# Build ordered (src_idx,dst_idx) pairs — 1-based indices into MESH_CFGS.
mesh_traffic_pair_list() {
    local mode="$1" n i j half q tmp_all
    n="${#MESH_CFGS[@]}"
    [ "$n" -ge 2 ] || return 0

    if [[ "$mode" =~ ^[0-9]+$ ]]; then
        tmp_all="$(mktemp /tmp/wg_mesh_allpairs.XXXXXX)"
        : > "$tmp_all"
        for i in $(seq 1 "$n"); do
            for j in $(seq 1 "$n"); do
                [ "$i" != "$j" ] && printf '%s %s\n' "$i" "$j" >> "$tmp_all"
            done
        done
        if command -v shuf >/dev/null 2>&1; then
            shuf -n "$mode" "$tmp_all"
        else
            head -n "$mode" "$tmp_all"
        fi
        rm -f "$tmp_all"
        return 0
    fi

    case "$mode" in
        all)
            for i in $(seq 1 "$n"); do
                for j in $(seq 1 "$n"); do
                    [ "$i" != "$j" ] && printf '%s %s\n' "$i" "$j"
                done
            done
            ;;
        ring)
            for i in $(seq 1 "$n"); do
                j=$((i % n + 1))
                printf '%s %s\n' "$i" "$j"
            done
            ;;
        key|*)
            for i in $(seq 1 "$n"); do
                j=$((i % n + 1))
                printf '%s %s\n' "$i" "$j"
            done
            half=$((n / 2))
            [ "$half" -ge 1 ] && printf '1 %s\n' "$((half + 1))"
            [ "$n" -ge 2 ] && printf '1 %s\n' "$n"
            q=$((n / 4)); [ "$q" -lt 1 ] && q=1
            printf '%s %s\n' "$((q + 1))" "$((n - q + 1))"
            ;;
    esac
}

mesh_bounce_config() {
    local cfg="$1"
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    if [ "$(json_field Status)" != "true" ]; then
        mesh_toggle_config_up "$cfg"
        return 0
    fi
    api GET "/api/toggleConfiguration/?configurationName=${cfg}"
    sleep 1
    api GET "/api/toggleConfiguration/?configurationName=${cfg}"
}

# Dataplane OK = ICMP alive AND peer transfer bytes increased on src iface (tunnel transit).
# Return 0 = ICMP+transfer, 1 = handshake-only OK, 2 = both failed.
# Sets MESH_PROBE_MODE to icmp_transfer|handshake|fail for pass labels.
mesh_probe_traffic_pair() {
    local src_cfg="$1" dst_cfg="$2" src_ip="$3" dst_ip="$4" pubkey="$5" handshake_max="$6"
    local before after delta ping_ok=0
    MESH_PROBE_MODE=fail

    before=0
    after=0
    if [ -n "$pubkey" ]; then
        before="$(mesh_wg_transfer_bytes "$src_cfg" "$pubkey")"
    fi
    if mesh_icmp_pair_ok "$src_ip" "$dst_ip"; then
        ping_ok=1
    fi
    sleep 1
    if [ -n "$pubkey" ]; then
        after="$(mesh_wg_transfer_bytes "$src_cfg" "$pubkey")"
    fi
    delta=$((after - before))
    if [ "$ping_ok" = "1" ] && [ "$delta" -gt 0 ]; then
        MESH_PROBE_MODE=icmp_transfer
        return 0
    fi
    if [ -n "$pubkey" ] && mesh_wg_handshake_ok "$src_cfg" "$pubkey" "$handshake_max"; then
        MESH_PROBE_MODE=handshake
        return 1
    fi
    MESH_PROBE_MODE=fail
    return 2
}

# Handshake max-age must cover batched bring-up + final settle + sequential probes.
mesh_handshake_max_age() {
    local batches=$(( (${#MESH_CFGS[@]} + MESH_BRINGUP_BATCH - 1) / MESH_BRINGUP_BATCH ))
    local window=$(( batches * MESH_BRINGUP_SETTLE + MESH_TRAFFIC_SETTLE ))
    local probe_slack=$(( ${#MESH_CFGS[@]} * 4 ))
    echo $(( window + MESH_TRAFFIC_TIMEOUT * 2 + probe_slack ))
}

mesh_verify_traffic() {
    local mode="$1" pairs_file src_idx dst_idx src_cfg dst_cfg src_ip dst_ip pubkey handshake_max
    local ok=0 fail=0 total=0 label
    local -a seen=() failed_pairs=()

    if [ "$MESH_TRAFFIC_VERIFY" = "0" ]; then
        test_skip "Mesh traffic verification" "MESH_TRAFFIC_VERIFY=0"
        return 0
    fi
    if ! check_container; then
        test_skip "Mesh traffic verification" "wiregate container not running"
        return 0
    fi

    echo ""
    echo "=== Mesh traffic verification (${MESH_TRAFFIC_PAIRS} paths) ==="

    api POST "/api/mesh/${MESH_ID}/apply" '{"create_new":false}'
    if ! assert_ok "Mesh apply (wire peers to configs)"; then
        test_fail "Mesh traffic verification" "apply failed ($(_ctx))"
        return 1
    fi

    mesh_bring_configs_up || return 1
    handshake_max="$(mesh_handshake_max_age)"
    echo "[mesh-stress] waiting ${MESH_TRAFFIC_SETTLE}s for handshakes (max_age=${handshake_max}s)..."
    sleep "$MESH_TRAFFIC_SETTLE"

    mesh_cache_config_pubkeys

    pairs_file="$(mktemp /tmp/wg_mesh_pairs.XXXXXX)"
    mesh_traffic_pair_list "$mode" > "$pairs_file"
    sort -u "$pairs_file" -o "$pairs_file"

    while read -r src_idx dst_idx; do
        [ -n "$src_idx" ] && [ -n "$dst_idx" ] || continue
        dup="${src_idx}:${dst_idx}"
        for s in "${seen[@]:-}"; do [ "$s" = "$dup" ] && continue 2; done
        seen+=("$dup")

        src_cfg="${MESH_CFGS[$((src_idx - 1))]}"
        dst_cfg="${MESH_CFGS[$((dst_idx - 1))]}"
        src_ip="$(mesh_node_tunnel_ip "$src_idx")"
        dst_ip="$(mesh_node_tunnel_ip "$dst_idx")"
        pubkey="$(mesh_node_pubkey "$dst_cfg")"
        total=$((total + 1))
        label="Mesh traffic ${src_cfg} → ${dst_cfg} (${src_ip} → ${dst_ip})"

        mesh_probe_traffic_pair "$src_cfg" "$dst_cfg" "$src_ip" "$dst_ip" "$pubkey" "$handshake_max"
        case $? in
            0)
                test_pass "$label ICMP+transfer"
                ok=$((ok + 1))
                ;;
            1)
                test_pass "$label (wg handshake; no tunnel transfer)"
                ok=$((ok + 1))
                ;;
            *)
                test_fail "$label" "ICMP+transfer and wg handshake check failed"
                fail=$((fail + 1))
                failed_pairs+=("${src_idx} ${dst_idx}")
                ;;
        esac
    done < "$pairs_file"

    if [ "${#failed_pairs[@]}" -gt 0 ]; then
        echo "[mesh-stress] ${#failed_pairs[@]} path(s) failed; bouncing interfaces and retrying..."
        for pair in "${failed_pairs[@]}"; do
            read -r src_idx dst_idx <<< "$pair"
            mesh_bounce_config "${MESH_CFGS[$((src_idx - 1))]}"
            mesh_bounce_config "${MESH_CFGS[$((dst_idx - 1))]}"
        done
        sleep "$MESH_TRAFFIC_SETTLE"
        handshake_max=$((handshake_max + MESH_TRAFFIC_SETTLE + MESH_TRAFFIC_TIMEOUT * 2))
        fail=0
        for pair in "${failed_pairs[@]}"; do
            read -r src_idx dst_idx <<< "$pair"
            src_cfg="${MESH_CFGS[$((src_idx - 1))]}"
            dst_cfg="${MESH_CFGS[$((dst_idx - 1))]}"
            src_ip="$(mesh_node_tunnel_ip "$src_idx")"
            dst_ip="$(mesh_node_tunnel_ip "$dst_idx")"
            pubkey="$(mesh_node_pubkey "$dst_cfg")"
            label="Mesh traffic ${src_cfg} → ${dst_cfg} (${src_ip} → ${dst_ip})"
            mesh_probe_traffic_pair "$src_cfg" "$dst_cfg" "$src_ip" "$dst_ip" "$pubkey" "$handshake_max"
            case $? in
                0)
                    test_pass "$label ICMP+transfer (retry)"
                    ok=$((ok + 1))
                    ;;
                1)
                    test_pass "$label (wg handshake; no tunnel transfer; retry)"
                    ok=$((ok + 1))
                    ;;
                *)
                    test_fail "$label (retry)" "ICMP+transfer and wg handshake check failed"
                    fail=$((fail + 1))
                    ;;
            esac
        done
    fi

    rm -f "$pairs_file"
    unset MESH_CFG_CACHE

    if [ "$total" -eq 0 ]; then
        test_skip "Mesh traffic pair summary" "no pairs generated"
        return 0
    fi
    if [ "$fail" -eq 0 ]; then
        test_pass "Mesh traffic verification summary (${ok}/${total} paths OK)"
        return 0
    fi
    test_fail "Mesh traffic verification summary" "${ok}/${total} paths OK, ${fail} failed"
    return 1
}

next_free_port() {
    local p="$1" used="$2"
    while [ "$p" -le 65535 ]; do
        if ! printf '%s\n' "$used" | grep -qx "$p"; then
            echo "$p"
            return 0
        fi
        p=$((p + 1))
    done
    echo "ERROR: no free port from $1" >&2
    return 1
}

echo "=========================================="
echo "WireGate Mesh Stress / Load Tests"
echo "=========================================="
_full_pairs="$(mesh_full_pair_count "$MESH_STRESS_NODES")"
echo "nodes=${MESH_STRESS_NODES} full_interconnect_pairs=${_full_pairs} churn_rounds=${MESH_CHURN_ROUNDS} churn_batch=${MESH_CHURN_BATCH}"
echo "read_storm=${MESH_READ_STORM} connect_storm=${MESH_CONNECT_STORM} sync_rounds=${MESH_SYNC_ROUNDS} concurrency=${MESH_STRESS_CONCURRENCY}"
echo ""

ensure_session || { finish_suite "Mesh Stress"; exit $?; }
echo ""

# ── Pre-clean stale MS_* artifacts ───────────────────────────────────────────
api GET "/api/getConfigurations"
stale="$(printf '%s' "$HTTP_BODY" | grep -Eo '"Name"[[:space:]]*:[[:space:]]*"(MS_[^"]*)"' \
    | sed -E 's/.*:[[:space:]]*"//; s/"$//' | sort -u || true)"
if [ -n "$stale" ]; then
    n=0
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1
        n=$((n + 1))
    done <<< "$stale"
    echo "Pre-clean: removed ${n} stale MS_* config(s)."
fi

# ── 1. Preflight ─────────────────────────────────────────────────────────────
api GET "/api/health"
if [ "$HTTP_STATUS" = "200" ] && printf '%s' "$HTTP_BODY" | grep -q '"status"[[:space:]]*:[[:space:]]*"healthy"'; then
    test_pass "Preflight health endpoint"
else
    test_fail "Preflight health endpoint" "$(_ctx)"
fi

api GET "/api/validateAuthentication"
[ "$HTTP_STATUS" = "200" ] && [ "$(json_field data)" = "true" ] \
    && test_pass "Preflight session valid" \
    || test_fail "Preflight session valid" "$(_ctx)"

api GET "/api/mesh/list"
assert_ok "Preflight mesh list"

api GET "/api/mesh/configurations"
assert_ok "Preflight mesh configurations"

# ── 2. Node registration — create MS_* configs ───────────────────────────────
if ! require_dashboard "Node registration preflight"; then
    finish_suite "Mesh Stress"
    exit 1
fi

api GET "/api/getConfigurations"
USED_PORTS="$(printf '%s' "$HTTP_BODY" | grep -oE '"ListenPort"[[:space:]]*:[[:space:]]*[0-9]+' | grep -oE '[0-9]+$' || true)"
base_port=52000
jf="$(mktemp /tmp/wg_mesh_create.XXXXXX)"
: > "$jf"
for i in $(seq 1 "$MESH_STRESS_NODES"); do
    cfg="MS_${TS}_${i}"
    MESH_CFGS+=("$cfg")
    oct=$((80 + (i / 256)))
    sub=$((i % 256))
    port="$(next_free_port "$base_port" "$USED_PORTS")"
    USED_PORTS="${USED_PORTS}
${port}"
    base_port=$((port + 1))
    printf 'POST%s/api/addConfiguration%s{"ConfigurationName":"%s","Address":"10.%s.%s.1/24","ListenPort":%s,"PrivateKey":"","Protocol":"wg"}\n' \
        "$TAB" "$TAB" "$cfg" "$oct" "$sub" "$port" >> "$jf"
done
parallel_jobs "Parallel create ${MESH_STRESS_NODES} mesh node configs" status "$jf"
rm -f "$jf"

for cfg in "${MESH_CFGS[@]}"; do
    track_config "$cfg"
done

if [ "${#MESH_CFGS[@]}" -lt 2 ]; then
    test_fail "Mesh stress setup" "need >=2 configs, got ${#MESH_CFGS[@]}"
    finish_suite "Mesh Stress"
    exit 1
fi

# Create mesh with all MS_* nodes registered at once.
_mesh_cfgs_json="$(mesh_configs_json MESH_CFGS)"
api POST "/api/mesh/create" \
    "{\"name\":\"MS_mesh_${TS}\",\"configurations\":${_mesh_cfgs_json}}"
if assert_ok "Create full mesh (${MESH_STRESS_NODES} nodes)"; then
    MESH_ID="$(json_field id)"
    if [ -n "$MESH_ID" ]; then
        track_mesh "$MESH_ID"
        test_pass "Full mesh id captured"
    else
        test_fail "Full mesh id captured" "no id in response ($(_ctx))"
    fi
else
    test_fail "Mesh stress abort" "could not create full mesh"
    finish_suite "Mesh Stress"
    exit 1
fi

mesh_full_interconnect "Initial full interconnect" MESH_CFGS
sleep "$MESH_SETTLE_SEC"

# ── 2b. Mesh traffic verification (full interconnect → apply → probe) ────────
mesh_verify_traffic "$MESH_TRAFFIC_PAIRS"

# ── 3. Node churn — remove batches, re-interconnect, re-add, restore full mesh ─
_churn_abort=0
for r in $(seq 1 "$MESH_CHURN_ROUNDS"); do
    if ! require_dashboard "Churn [$r] preflight"; then
        _churn_abort=1
        break
    fi

    start_idx=$(( (r - 1) * MESH_CHURN_BATCH ))
    end_idx=$((start_idx + MESH_CHURN_BATCH - 1))
    [ "$end_idx" -ge "${#MESH_CFGS[@]}" ] && end_idx=$((${#MESH_CFGS[@]} - 1))
    if [ "$start_idx" -gt "$end_idx" ]; then
        test_skip "Churn [$r] remove nodes" "no configs in batch (start=${start_idx})"
        continue
    fi

    batch_nodes=()
    for i in $(seq "$start_idx" "$end_idx"); do
        batch_nodes+=("${MESH_CFGS[$i]}")
    done

    jf="$(mktemp /tmp/wg_mesh_delnode.XXXXXX)"
    : > "$jf"
    for cfg in "${batch_nodes[@]}"; do
        printf 'DELETE%s/api/mesh/%s/node/%s%s\n' "$TAB" "$MESH_ID" "$cfg" "$TAB" >> "$jf"
    done
    parallel_jobs "Churn [$r] parallel remove nodes (${#batch_nodes[@]})" status "$jf"
    rm -f "$jf"
    sleep "$MESH_SETTLE_SEC"

    remaining_nodes=()
    for cfg in "${MESH_CFGS[@]}"; do
        _in_batch=0
        for b in "${batch_nodes[@]}"; do
            [ "$cfg" = "$b" ] && _in_batch=1 && break
        done
        [ "$_in_batch" = "0" ] && remaining_nodes+=("$cfg")
    done
    mesh_full_interconnect_storm "Churn [$r] interconnect remaining" remaining_nodes
    sleep "$MESH_SETTLE_SEC"

    mesh_read_storm "Churn [$r] mesh read storm" "$MESH_ID" "$MESH_READ_STORM"

    jf="$(mktemp /tmp/wg_mesh_addnode.XXXXXX)"
    : > "$jf"
    for cfg in "${batch_nodes[@]}"; do
        printf 'POST%s/api/mesh/%s/node%s{"configuration":"%s"}\n' \
            "$TAB" "$MESH_ID" "$TAB" "$cfg" >> "$jf"
    done
    parallel_jobs "Churn [$r] parallel re-add nodes (${#batch_nodes[@]})" status "$jf"
    rm -f "$jf"
    sleep "$MESH_SETTLE_SEC"

    mesh_full_interconnect_storm "Churn [$r] restore full interconnect" MESH_CFGS
    sleep "$MESH_SETTLE_SEC"
done

if [ "$_churn_abort" = "1" ]; then
    echo "[mesh-stress] node churn aborted early — attempting recovery..."
    wait_for_dashboard "Post-churn recovery" || true
    mesh_full_interconnect "Post-churn full interconnect recovery" MESH_CFGS
fi

sync_nodes=("${MESH_CFGS[@]}")

# ── 4. Concurrent mesh API read storms ───────────────────────────────────────
mesh_read_storm "Primary mesh read storm" "$MESH_ID" "$MESH_READ_STORM"

jf="$(mktemp /tmp/wg_mesh_suggest.XXXXXX)"
half=$((MESH_READ_STORM / 4)); [ "$half" -lt 4 ] && half=4
gen_repeat "$half" GET "/api/mesh/${MESH_ID}/suggest-ip" "" > "$jf"
parallel_jobs "Mesh suggest-ip read storm" http "$jf"
rm -f "$jf"

# ── 5. Preview / apply (plan-only) sync stress ───────────────────────────────
for sr in $(seq 1 "$MESH_SYNC_ROUNDS"); do
    jf="$(mktemp /tmp/wg_mesh_preview.XXXXXX)"
    gen_repeat "$MESH_READ_STORM" GET "/api/mesh/${MESH_ID}/preview" "" > "$jf"
    parallel_jobs "Sync round $sr preview storm" http "$jf"
    rm -f "$jf"

    jf="$(mktemp /tmp/wg_mesh_apply.XXXXXX)"
    gen_repeat "$MESH_CONNECT_STORM" POST "/api/mesh/${MESH_ID}/apply" '{"create_new":false}' > "$jf"
    parallel_jobs "Sync round $sr apply storm" http "$jf"
    rm -f "$jf"
    sleep "$MESH_SETTLE_SEC"
done

# Individual connection adds/removes under load.
if [ "${#sync_nodes[@]}" -ge 2 ]; then
    na="${sync_nodes[0]}"; nb="${sync_nodes[1]}"
    jf="$(mktemp /tmp/wg_mesh_conn.XXXXXX)"
    gen_repeat "$MESH_CONNECT_STORM" POST "/api/mesh/${MESH_ID}/connection" \
        "{\"node_a_id\":\"${na}\",\"node_b_id\":\"${nb}\",\"generate_preshared_key\":true}" > "$jf"
    # Duplicate connections may return status=false — treat as HTTP robustness.
    parallel_jobs "Connection add storm (HTTP)" http "$jf"
    rm -f "$jf"

    jf="$(mktemp /tmp/wg_mesh_conndel.XXXXXX)"
    gen_repeat "$((MESH_CONNECT_STORM / 2))" DELETE "/api/mesh/${MESH_ID}/connection?node_a_id=${na}&node_b_id=${nb}" "" > "$jf"
    parallel_jobs "Connection remove storm (HTTP)" http "$jf"
    rm -f "$jf"
fi

# ── 6. Cross-node operations (profile: mesh) ─────────────────────────────────
echo ""
echo "=== Cross-node mesh stress (node-b, profile: mesh) ==="

if docker ps --format '{{.Names}}' 2>/dev/null | grep -q "^${WG_NODE_B_CONTAINER}$"; then
    compose_wait_service_healthy "$WG_NODE_B_CONTAINER" 120 || true
    nb_code=$(curl "${CURL_BASE_OPTS[@]}" -o /dev/null -w '%{http_code}' \
        "${WG_NODE_B_URL}/api/health" 2>/dev/null || echo "000")
    if [ "$nb_code" = "200" ]; then
        test_pass "Cross-node node-b healthy"
    else
        test_fail "Cross-node node-b healthy" "HTTP ${nb_code}"
    fi

    NB_COOKIE="/tmp/wg_mesh_stress_nodeb_cookies.txt"
    NB_CSRF="/tmp/wg_mesh_stress_nodeb_csrf.txt"
    cross_list_storm() {
        local base_url="$1" cookie="$2" n="$3" out="$4"
        local i c ok=0
        for i in $(seq 1 "$n"); do
            c=$(curl "${CURL_BASE_OPTS[@]}" -b "$cookie" \
                -o /dev/null -w '%{http_code}' \
                "${base_url}/api/mesh/list" 2>/dev/null || echo "000")
            [ "$c" = "200" ] && ok=$((ok + 1))
        done
        printf '%s %s\n' "$ok" "$n" > "$out"
    }

    rm -f "$NB_COOKIE" "$NB_CSRF"
    if ( export TEST_APP_URL="$WG_NODE_B_URL" COOKIE_FILE="$NB_COOKIE" CSRF_TOKEN_FILE="$NB_CSRF"
         authenticate >/dev/null 2>&1 ); then
        half=$((MESH_READ_STORM / 4)); [ "$half" -lt 8 ] && half=8
        na_out="$(mktemp /tmp/wg_mesh_xnode_a.XXXXXX)"
        nb_out="$(mktemp /tmp/wg_mesh_xnode_b.XXXXXX)"
        cross_list_storm "$TEST_APP_URL" "$COOKIE_FILE" "$half" "$na_out" &
        cross_list_storm "$WG_NODE_B_URL" "$NB_COOKIE" "$half" "$nb_out" &
        wait
        read -r ok_a total_a < "$na_out"
        read -r ok_b total_b < "$nb_out"
        rm -f "$na_out" "$nb_out"
        cross_ok=$((ok_a + ok_b))
        cross_total=$((total_a + total_b))
        if [ "$ok_a" -eq "$total_a" ]; then
            test_pass "Cross-node node-a mesh list storm ($ok_a/$total_a = 100%)"
        else
            test_fail "Cross-node node-a mesh list storm" "$ok_a/$total_a succeeded"
        fi
        if [ "$ok_b" -eq "$total_b" ]; then
            test_pass "Cross-node node-b mesh list storm ($ok_b/$total_b = 100%)"
        else
            test_fail "Cross-node node-b mesh list storm" "$ok_b/$total_b succeeded"
        fi
        if [ "$cross_ok" -eq "$cross_total" ] && [ "$cross_total" -gt 0 ]; then
            test_pass "Cross-node concurrent mesh reads ($cross_ok/$cross_total)"
        else
            test_fail "Cross-node concurrent mesh reads" "$cross_ok/$cross_total"
        fi
    else
        test_fail "Cross-node node-b authentication" "could not authenticate"
    fi
    rm -f "$NB_COOKIE" "$NB_CSRF"
else
    test_skip "Cross-node mesh stress" "node-b not running (COMPOSE_PROFILES=mesh)"
fi

# ── 7. Recovery ──────────────────────────────────────────────────────────────
mesh_read_storm "Post-stress mesh read storm" "$MESH_ID" "$((MESH_READ_STORM / 2))"

rate_reserve 4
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

api GET "/api/mesh/${MESH_ID}"
assert_ok "Post-stress mesh still retrievable"

# ── 8. Cleanup (explicit; EXIT trap also runs) ───────────────────────────────
if [ -n "$MESH_ID" ]; then
    api DELETE "/api/mesh/${MESH_ID}"
    if assert_ok "Delete stress mesh"; then
        untrack_mesh "$MESH_ID"
        MESH_ID=""
    fi
fi

for cfg in "${MESH_CFGS[@]}"; do
    api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}" >/dev/null 2>&1
    untrack_config "$cfg"
done
test_pass "Cleanup MS_* configs and mesh"

finish_suite "Mesh Stress"
exit $?
