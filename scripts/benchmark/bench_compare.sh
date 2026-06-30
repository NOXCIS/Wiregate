#!/bin/bash
# Run every supported benchmark in simple then scale; print per-bench ratio tables.
# Called directly: bench_compare.sh            (runs all benchmarks)
# Called from run_all_benchmarks.sh: bench_compare.sh simple   (first arg ignored — always runs all)
set -euo pipefail
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$BENCH_DIR/_bench_common.sh"

BENCH_NAMES=(get_configurations churn weir_batch)

for BENCH_NAME in "${BENCH_NAMES[@]}"; do
    case "$BENCH_NAME" in
        get_configurations) RUNNER="$BENCH_DIR/bench_get_configurations.sh" ;;
        churn)              RUNNER="$BENCH_DIR/bench_churn.sh" ;;
        weir_batch)         RUNNER="$BENCH_DIR/bench_weir_batch.sh" ;;
        *) continue ;;
    esac

    chmod +x "$RUNNER"

    SIMPLE_JSON=""
    SCALE_JSON=""
    for mode in simple scale; do
        echo "=== bench_compare: $BENCH_NAME mode=$mode ==="
        out="$("$RUNNER" "$mode")" || true
        json_file="$(printf '%s\n' "$out" | grep -E '^Wrote ' | sed 's/^Wrote //' | tail -1)"
        if [ "$mode" = "simple" ]; then SIMPLE_JSON="$json_file"; else SCALE_JSON="$json_file"; fi
    done

    python3 - <<PY || true
import json
from pathlib import Path

def load(p):
    if not p:
        return {}
    return json.loads(Path(p).read_text())

s, sc = load("$SIMPLE_JSON"), load("$SCALE_JSON")
bench = s.get("bench") or sc.get("bench") or "$BENCH_NAME"

def metric(row, *keys):
    for k in keys:
        if k in row:
            return row[k]
    return None

rows = []
for label, key in [
    ("wall_s", "wall_s"),
    ("get_config spacing", "get_config_avg_spacing_s"),
    ("rps", "rps"),
    ("p95_ms", "p95_ms"),
    ("pass", "pass"),
    ("fail", "fail"),
]:
    sv, xv = metric(s, key), metric(sc, key)
    if sv is None and xv is None:
        continue
    ratio = ""
    if isinstance(sv, (int, float)) and isinstance(xv, (int, float)) and sv:
        ratio = f"{xv/sv:.2f}x"
    rows.append((label, sv, xv, ratio))

print(f"\nBenchmark compare: {bench}")
print(f"{'metric':<22} {'simple':>12} {'scale':>12} {'scale/simple':>14}")
print("-" * 64)
for label, sv, xv, ratio in rows:
    print(f"{label:<22} {str(sv):>12} {str(xv):>12} {ratio:>14}")
PY
done
