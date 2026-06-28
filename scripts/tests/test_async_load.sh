#!/bin/bash
# Async concurrency benchmark — informational throughput/latency measurement.
#
# Not a pass/fail stress suite.  Exercises read-oriented endpoints at ramping
# concurrency and prints an ASCII metrics table plus JSON artifact.
#
# Run against an already-up stack:
#   NO_LIFECYCLE=1 bash scripts/tests/test_async_load.sh
#
# Tunables:
#   ASYNC_BENCH_CONCURRENCY=1,10,25,50,100,200
#   ASYNC_BENCH_REQUESTS=200
#   ASYNC_BENCH_OUTPUT=path/to/results.json   (optional)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "async_load"

ASYNC_BENCH_CONCURRENCY="${ASYNC_BENCH_CONCURRENCY:-1,10,25,50,100,200}"
ASYNC_BENCH_REQUESTS="${ASYNC_BENCH_REQUESTS:-200}"

echo "=========================================="
echo "WireGate Async Concurrency Benchmark"
echo "=========================================="
echo "Target: ${TEST_APP_URL}"
echo "Concurrency levels: ${ASYNC_BENCH_CONCURRENCY}"
echo "Requests per level: ${ASYNC_BENCH_REQUESTS}"
echo ""

if [ "${NO_LIFECYCLE:-0}" != "1" ]; then
    compose_up wiregate || exit 1
    compose_wait_healthy 180 || exit 1
else
    code=$(curl "${CURL_BASE_OPTS[@]}" -o /dev/null -w '%{http_code}' \
        "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")
    if [ "$code" != "200" ]; then
        echo "WireGate unreachable at ${TEST_APP_URL} (HTTP ${code})" >&2
        exit 1
    fi
    echo "Stack reachable (NO_LIFECYCLE=1)"
fi

ensure_session || exit 1
echo ""

bench_args=(
    --url "$TEST_APP_URL"
    --concurrency "$ASYNC_BENCH_CONCURRENCY"
    --requests-per-level "$ASYNC_BENCH_REQUESTS"
    --cookie-file "$COOKIE_FILE"
    --csrf-file "$CSRF_TOKEN_FILE"
)
[ -n "${ASYNC_BENCH_OUTPUT:-}" ] && bench_args+=(--output "$ASYNC_BENCH_OUTPUT")

if ! python3 "$SCRIPT_DIR/benchmark_async_concurrency.py" "${bench_args[@]}"; then
    echo "Benchmark script failed" >&2
    exit 1
fi

echo "Benchmark complete (informational — exit 0)"
exit 0
