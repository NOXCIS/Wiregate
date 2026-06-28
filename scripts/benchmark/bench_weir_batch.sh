#!/bin/bash
# traffic-weir batch set+remove only (default 100 peers × 3 rounds).
set -euo pipefail
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$BENCH_DIR/_bench_common.sh"

MODE="${1:-${BENCH_MODE:-simple}}"
SKIP_STACK="${BENCH_SKIP_STACK:-0}"

STRESS_WEIR_PEERS="${STRESS_WEIR_PEERS:-100}"
STRESS_WEIR_ROUNDS="${STRESS_WEIR_ROUNDS:-3}"

if [ "$SKIP_STACK" != "1" ]; then
    bench_ensure_stack "$MODE"
else
    bench_set_mode "$MODE"
    ensure_session || exit 1
fi

if ! traffic_weir_available; then
    echo "traffic-weir unavailable — skipping weir batch bench" >&2
    OUT_JSON="$BENCH_OUT_DIR/weir_batch-${MODE}-skipped-$(date -u +%Y%m%dT%H%M%SZ).json"
    bench_write_json "$OUT_JSON" "{\"bench\":\"weir_batch\",\"mode\":\"$MODE\",\"skipped\":true,\"reason\":\"traffic-weir unavailable\",\"ts\":\"$(bench_ts)\"}"
    exit 0
fi

TS="$(date +%s | cut -c6-)"
weir_cfg="bw${TS}"
weir_port=54000
PASS=0
FAIL=0

cleanup_weir() {
    api POST "/api/deleteConfiguration" "{\"Name\":\"${weir_cfg}\"}" >/dev/null 2>&1 || true
}
trap cleanup_weir EXIT

WALL_START="$(date +%s.%N)"

api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${weir_cfg}\",\"Address\":\"10.90.0.1/24\",\"ListenPort\":${weir_port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then PASS=$((PASS + 1)); else FAIL=$((FAIL + 1)); fi

api POST "/api/addPeers/${weir_cfg}" \
    "{\"bulkAdd\":true,\"bulkAddAmount\":${STRESS_WEIR_PEERS},\"preshared_key_bulkAdd\":false}" >/dev/null
sleep 2

api GET "/api/getWireguardConfigurationInfo?configurationName=${weir_cfg}"
weir_keys=()
while IFS= read -r line; do
    [ -n "$line" ] && weir_keys+=("$line")
done < <(printf '%s' "$HTTP_BODY" | grep -Eo '"id"[[:space:]]*:[[:space:]]*"[^"]+"' | sed -E 's/.*:[[:space:]]*"//; s/"$//')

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

if [ "$weir_ready" != "1" ]; then
    echo "Weir warm-up failed" >&2
    FAIL=$((FAIL + 1))
else
    weir_total="${#weir_keys[@]}"
    for wr in $(seq 1 "$STRESS_WEIR_ROUNDS"); do
        peers_json=""
        for k in "${weir_keys[@]}"; do
            [ -n "$peers_json" ] && peers_json+=","
            peers_json+="{\"peer_key\":\"${k}\",\"upload_rate\":5,\"download_rate\":10,\"scheduler_type\":\"htb\"}"
        done
        api POST "/api/set_peer_rate_limits_batch" \
            "{\"interface\":\"${weir_cfg}\",\"peers\":[${peers_json}]}"
        if [ "$(json_status)" = "true" ]; then PASS=$((PASS + weir_total)); else FAIL=$((FAIL + weir_total)); fi

        rm_peers_json=""
        for k in "${weir_keys[@]}"; do
            [ -n "$rm_peers_json" ] && rm_peers_json+=","
            rm_peers_json+="{\"peer_key\":\"${k}\"}"
        done
        api POST "/api/remove_peer_rate_limits_batch" \
            "{\"interface\":\"${weir_cfg}\",\"peers\":[${rm_peers_json}]}"
        if [ "$(json_status)" = "true" ]; then PASS=$((PASS + weir_total)); else FAIL=$((FAIL + weir_total)); fi
    done
fi

WALL_END="$(date +%s.%N)"
WALL_S="$(python3 - <<PY
print(f"{float('$WALL_END') - float('$WALL_START'):.2f}")
PY
)"

TS_TAG="$(date -u +"%Y%m%dT%H%M%SZ")"
OUT_JSON="$BENCH_OUT_DIR/weir_batch-${MODE}-${TS_TAG}.json"
PAYLOAD="$(python3 - <<PY
import json
print(json.dumps({
    "bench": "weir_batch",
    "mode": "$MODE",
    "wall_s": float("$WALL_S"),
    "pass": int("$PASS"),
    "fail": int("$FAIL"),
    "rounds": int("$STRESS_WEIR_ROUNDS"),
    "peers": int("${#weir_keys[@]}"),
    "ts": "$(bench_ts)",
}))
PY
)"
bench_write_json "$OUT_JSON" "$PAYLOAD"
echo "Wrote $OUT_JSON"
