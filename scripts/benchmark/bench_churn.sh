#!/bin/bash
# Churn-only benchmark: 3 rounds × 8 configs × 10 peers (defaults).
set -euo pipefail
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$BENCH_DIR/_bench_common.sh"

MODE="${1:-${BENCH_MODE:-simple}}"
SKIP_STACK="${BENCH_SKIP_STACK:-0}"

STRESS_CHURN_ROUNDS="${STRESS_CHURN_ROUNDS:-3}"
STRESS_CHURN_CONFIGS="${STRESS_CHURN_CONFIGS:-8}"
STRESS_PEERS_PER_CONFIG="${STRESS_PEERS_PER_CONFIG:-10}"
STRESS_CONCURRENCY="${STRESS_CONCURRENCY:-40}"
STRESS_SETTLE_SEC="${STRESS_SETTLE_SEC:-2}"
STRESS_RATE_BUDGET=0

if [ "$SKIP_STACK" != "1" ]; then
    bench_ensure_stack "$MODE"
else
    bench_set_mode "$MODE"
    ensure_session || exit 1
fi

refresh_session 2>/dev/null || ensure_session || exit 1

# Reclaim stale bench configs / hammer leftovers that squat fixed ports.
api GET "/api/getConfigurations"
stale="$(printf '%s' "$HTTP_BODY" | grep -Eo '"Name"[[:space:]]*:[[:space:]]*"(BC_[^"]*|SS_[^"]*|sw[0-9][^"]*|bw[0-9][^"]*)"' \
    | sed -E 's/.*:[[:space:]]*"//; s/"$//' | sort -u || true)"
if [ -n "$stale" ]; then
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1 || true
    done <<< "$stale"
fi

TAB="$(printf '\t')"
TS="$(date +%s | cut -c6-)"
CREATED_CONFIGS_FILE="$(mktemp /tmp/wg_bench_churn_cfgs.XXXXXX)"
: > "$CREATED_CONFIGS_FILE"
track_config() { printf '%s\n' "$1" >> "$CREATED_CONFIGS_FILE"; }
untrack_config() {
    [ -f "$CREATED_CONFIGS_FILE" ] || return 0
    grep -vxF "$1" "$CREATED_CONFIGS_FILE" > "${CREATED_CONFIGS_FILE}.t" 2>/dev/null || : > "${CREATED_CONFIGS_FILE}.t"
    mv "${CREATED_CONFIGS_FILE}.t" "$CREATED_CONFIGS_FILE"
}
cleanup_churn() {
    [ -f "$CREATED_CONFIGS_FILE" ] || return 0
    local name
    while IFS= read -r name; do
        [ -n "$name" ] || continue
        api POST "/api/deleteConfiguration" "{\"Name\":\"${name}\"}" >/dev/null 2>&1 || true
    done < "$CREATED_CONFIGS_FILE"
    rm -f "$CREATED_CONFIGS_FILE" "${CREATED_CONFIGS_FILE}.t"
}
trap cleanup_churn EXIT

# Minimal parallel runner (no test framework).
_run_wave() {
    local mode="$1" jobfile="$2" outdir="$3"
    local conc="$STRESS_CONCURRENCY" csrf i=0 total ok=0 c
    csrf="$(get_csrf_token)"
    [ -n "$csrf" ] || { refresh_session 2>/dev/null || true; csrf="$(get_csrf_token)"; }
    mkdir -p "$outdir"
    while IFS="$TAB" read -r m path body; do
        [ -n "$m" ] || continue
        i=$((i + 1))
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
    if [ "$total" -eq 0 ]; then
        echo "0 0"
        return 0
    fi
    for n in $(seq 1 "$total"); do
        c="$(cat "$outdir/$n.code" 2>/dev/null | tr -d '[:space:]')"
        if [ "$c" = "200" ]; then
            if [ "$mode" = "status" ]; then
                grep -Eq '"status"[[:space:]]*:[[:space:]]*true' "$outdir/$n.body" 2>/dev/null && ok=$((ok + 1))
            else
                ok=$((ok + 1))
            fi
        fi
    done
    echo "$ok $total"
}

PASS=0
FAIL=0
GET_CONFIG_TIMES=""
WALL_START="$(date +%s.%N)"

for r in $(seq 1 "$STRESS_CHURN_ROUNDS"); do
    round_cfgs=()
    for i in $(seq 1 "$STRESS_CHURN_CONFIGS"); do
        round_cfgs+=("BC_${TS}_${r}_${i}")
    done

    jf="$(mktemp /tmp/wg_bench_churn_create.XXXXXX)"
    : > "$jf"
    for i in $(seq 1 "$STRESS_CHURN_CONFIGS"); do
        cfg="${round_cfgs[$((i - 1))]}"
        addr="10.$((100 + r)).$((i)).1/24"
        port=$((53000 + r * 50 + i))
        printf 'POST%s/api/addConfiguration%s{"ConfigurationName":"%s","Address":"%s","ListenPort":%s,"PrivateKey":"","Protocol":"wg"}\n' \
            "$TAB" "$TAB" "$cfg" "$addr" "$port" >> "$jf"
    done
    read -r c_ok c_total <<< "$(_run_wave status "$jf" "$(mktemp -d /tmp/wg_bench_pj.XXXXXX)")"
    PASS=$((PASS + c_ok)); FAIL=$((FAIL + c_total - c_ok))
    for cfg in "${round_cfgs[@]}"; do track_config "$cfg"; done
    rm -f "$jf"

    jf="$(mktemp /tmp/wg_bench_churn_bulk.XXXXXX)"
    : > "$jf"
    for cfg in "${round_cfgs[@]}"; do
        printf 'POST%s/api/addPeers/%s%s{"bulkAdd":true,"bulkAddAmount":%s,"preshared_key_bulkAdd":false}\n' \
            "$TAB" "$cfg" "$TAB" "$STRESS_PEERS_PER_CONFIG" >> "$jf"
    done
    read -r b_ok b_total <<< "$(_run_wave status "$jf" "$(mktemp -d /tmp/wg_bench_pj.XXXXXX)")"
    PASS=$((PASS + b_ok)); FAIL=$((FAIL + b_total - b_ok))
    rm -f "$jf"
    sleep "$STRESS_SETTLE_SEC"

    gc_ts="$(date +%s.%N)"
    api GET "/api/getConfigurations"
    if [ "$HTTP_STATUS" = "200" ]; then
        GET_CONFIG_TIMES+="${gc_ts}"$'\n'
        PASS=$((PASS + 1))
    else
        FAIL=$((FAIL + 1))
    fi

    jf="$(mktemp /tmp/wg_bench_churn_del.XXXXXX)"
    : > "$jf"
    for cfg in "${round_cfgs[@]}"; do
        printf 'POST%s/api/deleteConfiguration%s{"Name":"%s"}\n' "$TAB" "$TAB" "$cfg" >> "$jf"
    done
    read -r d_ok d_total <<< "$(_run_wave status "$jf" "$(mktemp -d /tmp/wg_bench_pj.XXXXXX)")"
    PASS=$((PASS + d_ok)); FAIL=$((FAIL + d_total - d_ok))
    for cfg in "${round_cfgs[@]}"; do untrack_config "$cfg"; done
    rm -f "$jf"
    sleep "$STRESS_SETTLE_SEC"
done

WALL_END="$(date +%s.%N)"
WALL_S="$(python3 - <<PY
print(f"{float('$WALL_END') - float('$WALL_START'):.2f}")
PY
)"
SPACING="$(printf '%s\n' "$GET_CONFIG_TIMES" | bench_measure_get_config_spacing)"

TS_TAG="$(date -u +"%Y%m%dT%H%M%SZ")"
OUT_JSON="$BENCH_OUT_DIR/churn-${MODE}-${TS_TAG}.json"
PAYLOAD="$(python3 - <<PY
import json
print(json.dumps({
    "bench": "churn",
    "mode": "$MODE",
    "wall_s": float("$WALL_S"),
    "get_config_avg_spacing_s": float("$SPACING"),
    "pass": int("$PASS"),
    "fail": int("$FAIL"),
    "rounds": int("$STRESS_CHURN_ROUNDS"),
    "configs_per_round": int("$STRESS_CHURN_CONFIGS"),
    "peers_per_config": int("$STRESS_PEERS_PER_CONFIG"),
    "ts": "$(bench_ts)",
}))
PY
)"
bench_write_json "$OUT_JSON" "$PAYLOAD"
echo "Wrote $OUT_JSON"
