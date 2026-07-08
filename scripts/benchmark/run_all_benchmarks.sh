#!/bin/bash
# Run all targeted benchmark slices for one mode; write timestamped summary JSON.
set -euo pipefail
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$BENCH_DIR/_bench_common.sh"

MODE="${1:-${BENCH_MODE:-simple}}"
SKIP_STACK="${BENCH_SKIP_STACK:-0}"
export BENCH_SKIP_STACK="$SKIP_STACK"

chmod +x "$BENCH_DIR"/bench_*.sh

SUMMARY_TS="$(date -u +"%Y%m%dT%H%M%SZ")"
SUMMARY_FILE="$BENCH_OUT_DIR/summary-${MODE}-${SUMMARY_TS}.json"
RESULTS=()

run_slice() {
    local name="$1" script="$2"
    echo ""
    echo "========== run_all_benchmarks: $name (mode=$MODE) =========="
    local out json_file
    out="$("$script" "$MODE")" || true
    json_file="$(printf '%s\n' "$out" | grep -E '^Wrote ' | sed 's/^Wrote //' | tail -1)"
    if [ -n "$json_file" ] && [ -f "$json_file" ]; then
        RESULTS+=("$json_file")
    fi
    refresh_session 2>/dev/null || true
}

# First slice recreates stack; subsequent slices reuse session.
# Each slice measures one dimension in the current MODE.  We deliberately do
# NOT run bench_compare.sh here: it re-runs every benchmark in BOTH simple and
# scale modes, which is redundant with these slices and breaks in a
# single-mode run (the stack is not switched between modes).  For a true
# cross-mode comparison, invoke scripts/benchmark/bench_compare.sh directly.
run_slice get_configurations "$BENCH_DIR/bench_get_configurations.sh"
export BENCH_SKIP_STACK=1
run_slice churn "$BENCH_DIR/bench_churn.sh"
run_slice weir_batch "$BENCH_DIR/bench_weir_batch.sh"
run_slice mesh "$BENCH_DIR/bench_mesh.sh"

python3 - <<PY > "$SUMMARY_FILE"
import json
from pathlib import Path
from datetime import datetime, timezone

files = [
$(printf '    "%s",\n' "${RESULTS[@]}")
]
rows = []
for f in files:
    p = Path(f)
    if p.is_file():
        rows.append(json.loads(p.read_text()))
print(json.dumps({
    "summary_ts": "$SUMMARY_TS",
    "mode": "$MODE",
    "benchmarks": rows,
    "finished_at": datetime.now(timezone.utc).isoformat(),
}, indent=2))
PY

echo ""
echo "Summary written to $SUMMARY_FILE"
cat "$SUMMARY_FILE"
