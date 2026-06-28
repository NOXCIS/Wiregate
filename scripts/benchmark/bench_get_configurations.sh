#!/bin/bash
# Measure getConfigurations throughput/latency via benchmark_async_concurrency.py.
set -euo pipefail
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=_bench_common.sh
source "$BENCH_DIR/_bench_common.sh"

MODE="${1:-${BENCH_MODE:-simple}}"
CONCURRENCY="${BENCH_GET_CONCURRENCY:-1,25,50,100}"
REQUESTS="${BENCH_GET_REQUESTS:-100}"
SKIP_STACK="${BENCH_SKIP_STACK:-0}"

if [ "$SKIP_STACK" != "1" ]; then
    bench_ensure_stack "$MODE"
else
    bench_set_mode "$MODE"
    ensure_session || exit 1
fi

TS_TAG="$(date -u +"%Y%m%dT%H%M%SZ")"
OUT_JSON="$BENCH_OUT_DIR/get_configurations-${MODE}-${TS_TAG}.json"
PY_OUT="$BENCH_OUT_DIR/.async-bench-${MODE}-${TS_TAG}.json"

if bench_aiohttp_available; then
    echo "Using aiohttp backend for getConfigurations benchmark"
else
    echo "aiohttp not installed — using urllib+threads fallback (pip install aiohttp recommended)"
fi

START_EPOCH="$(date +%s.%N)"
python3 "$ROOT_DIR/scripts/benchmark_async_concurrency.py" \
    --url "$TEST_APP_URL" \
    --concurrency "$CONCURRENCY" \
    --requests-per-level "$REQUESTS" \
    --scenarios getConfigurations \
    --cookie-file "$COOKIE_FILE" \
    --csrf-file "$CSRF_TOKEN_FILE" \
    --output "$PY_OUT" \
    --insecure
END_EPOCH="$(date +%s.%N)"
WALL_S="$(python3 - <<PY
start, end = float("$START_EPOCH"), float("$END_EPOCH")
print(f"{end - start:.2f}")
PY
)"

# Summarize highest-concurrency getConfigurations slice.
read -r PASS FAIL RPS P50 P95 <<< "$(python3 - <<PY
import json
from pathlib import Path
p = Path("$PY_OUT")
data = json.loads(p.read_text())
rows = [r for r in data.get("results", []) if r.get("scenario") == "getConfigurations"]
if not rows:
    print("0 0 0 0 0")
else:
    best = max(rows, key=lambda r: r.get("concurrency", 0))
    print(
        best.get("success_count", 0),
        best.get("error_count", 0),
        best.get("rps", 0),
        best.get("p50_ms", 0),
        best.get("p95_ms", 0),
    )
PY
)"

PAYLOAD="$(python3 - <<PY
import json
print(json.dumps({
    "bench": "get_configurations",
    "mode": "$MODE",
    "wall_s": float("$WALL_S"),
    "rps": float("$RPS"),
    "p50_ms": float("$P50"),
    "p95_ms": float("$P95"),
    "pass": int("$PASS"),
    "fail": int("$FAIL"),
    "requests_per_level": int("$REQUESTS"),
    "concurrency_levels": "$CONCURRENCY".split(","),
    "detail_file": "$PY_OUT",
    "ts": "$(bench_ts)",
}))
PY
)"
bench_write_json "$OUT_JSON" "$PAYLOAD"
echo "Wrote $OUT_JSON"
