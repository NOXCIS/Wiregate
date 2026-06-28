#!/bin/bash
# Mesh stress benchmark slice — runs test_mesh_stress.sh with bench-sized defaults.
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=_bench_common.sh
source "$BENCH_DIR/_bench_common.sh"

MODE="${1:-${BENCH_MODE:-simple}}"
SKIP_STACK="${BENCH_SKIP_STACK:-0}"

# Bench defaults (lighter than full stress hammer).
export MESH_STRESS_NODES="${MESH_STRESS_NODES:-12}"
export MESH_STRESS_ROUNDS="${MESH_STRESS_ROUNDS:-2}"
export MESH_STRESS_CONCURRENCY="${MESH_STRESS_CONCURRENCY:-20}"
export MESH_READ_STORM="${MESH_READ_STORM:-80}"
export MESH_CONNECT_STORM="${MESH_CONNECT_STORM:-40}"
export MESH_SYNC_ROUNDS="${MESH_SYNC_ROUNDS:-2}"
export MESH_CHURN_BATCH="${MESH_CHURN_BATCH:-3}"
export MESH_RATE_BUDGET="${MESH_RATE_BUDGET:-0}"

if [ "$SKIP_STACK" != "1" ]; then
    bench_ensure_stack "$MODE"
else
    bench_set_mode "$MODE"
    ensure_session || exit 1
fi

WALL_START="$(date +%s.%N)"
NO_LIFECYCLE=1 bash "$ROOT_DIR/scripts/tests/test_mesh_stress.sh"
RC=$?
WALL_END="$(date +%s.%N)"

WALL_S="$(python3 - <<PY
print(f"{float('$WALL_END') - float('$WALL_START'):.2f}")
PY
)"

REPORT="$WG_TEST_RESULTS_DIR/api-tests-mesh_stress.json"
read -r PASS FAIL SKIPPED <<< "$(python3 - <<PY
import json
from pathlib import Path
p = Path("$REPORT")
if not p.is_file():
    print("0 0 0")
else:
    d = json.loads(p.read_text())
    print(d.get("passed", 0), d.get("failed", 0), d.get("skipped", 0))
PY
)"

TS_TAG="$(date -u +"%Y%m%dT%H%M%SZ")"
OUT_JSON="$BENCH_OUT_DIR/mesh-${MODE}-${TS_TAG}.json"
PAYLOAD="$(python3 - <<PY
import json
print(json.dumps({
    "bench": "mesh_stress",
    "mode": "$MODE",
    "wall_s": float("$WALL_S"),
    "exit_code": int("$RC"),
    "pass": int("$PASS"),
    "fail": int("$FAIL"),
    "skipped": int("$SKIPPED"),
    "nodes": int("$MESH_STRESS_NODES"),
    "rounds": int("$MESH_STRESS_ROUNDS"),
    "read_storm": int("$MESH_READ_STORM"),
    "connect_storm": int("$MESH_CONNECT_STORM"),
    "detail_file": "$REPORT",
    "ts": "$(bench_ts)",
}))
PY
)"
bench_write_json "$OUT_JSON" "$PAYLOAD"
echo "Wrote $OUT_JSON"
exit "$RC"
