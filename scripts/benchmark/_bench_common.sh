#!/bin/bash
# Shared helpers for WireGate targeted benchmarks (not full hammer).
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$BENCH_DIR/../.." && pwd)"
source "$ROOT_DIR/scripts/test_helpers.sh"

BENCH_MODE="${BENCH_MODE:-${WG_DASHBOARD_TYPE:-simple}}"
BENCH_OUT_DIR="${BENCH_OUT_DIR:-$ROOT_DIR/test-results/benchmarks}"
mkdir -p "$BENCH_OUT_DIR"

bench_ts() {
    date -u +"%Y-%m-%dT%H:%M:%SZ"
}

bench_write_json() {
    # bench_write_json FILE JSON_OBJECT
    local out="$1" payload="$2"
    printf '%s\n' "$payload" > "$out"
    echo "$payload"
}

bench_set_mode() {
    local mode="${1:-simple}"
    case "$mode" in
        simple|scale) ;;
        *)
            echo "bench_set_mode: invalid mode '$mode' (expected simple or scale)" >&2
            return 1
            ;;
    esac
    export WG_DASHBOARD_TYPE="$mode"
    export DASHBOARD_TYPE="$mode"
    export WG_TEST_RESULTS_DIR="$ROOT_DIR/test-results/benchmarks/$mode"
    export BENCH_MODE="$mode"
    mkdir -p "$WG_TEST_RESULTS_DIR/logs"
}

bench_image_stale() {
    # Returns 0 when wiregate image is older than key source files.
    local img_id img_created src_newest
    img_id="$(docker images -q wiregate:prod 2>/dev/null | head -1)"
    [ -n "$img_id" ] || return 0
    img_created="$(docker inspect -f '{{.Created}}' "$img_id" 2>/dev/null || echo "")"
    [ -n "$img_created" ] || return 0
    src_newest="$(find "$ROOT_DIR/Src/wiregate" "$ROOT_DIR/Dockerfile" -type f -printf '%T@\n' 2>/dev/null \
        | sort -n | tail -1)"
    [ -n "$src_newest" ] || return 1
    local img_epoch="${img_created%.*}"
    img_epoch="$(date -d "$img_epoch" +%s 2>/dev/null || echo 0)"
    local src_epoch="${src_newest%.*}"
    [ "${src_epoch%%.*}" -gt "$img_epoch" ] 2>/dev/null
}

bench_ensure_stack() {
    local mode="$1"
    bench_set_mode "$mode"
    echo "=== Benchmark stack prep (mode=${mode}) ==="
    if [ -n "${CI:-}" ] && docker images -q wiregate:prod >/dev/null 2>&1; then
        echo "CI: using pre-built wiregate:prod from build:docker"
    elif bench_image_stale; then
        echo "Source newer than image — quick rebuild..."
        ( cd "$ROOT_DIR" && compose build wiregate )
    else
        echo "Image appears current — skipping rebuild"
    fi
    if docker ps --format '{{.Names}}' 2>/dev/null | grep -qx "$WIREGATE_CONTAINER"; then
        compose_recreate_wiregate
    else
        # Match run_all_tests.sh: host health checks use the socat proxy on 6080.
        compose_up redis postgres wiregate dashboard-proxy test-client
    fi
    compose up -d dashboard-proxy
    compose_wait_healthy "$(compose_health_wait_seconds "$mode")"
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
    ensure_session || return 1
}

bench_measure_get_config_spacing() {
    # Echo average seconds between getConfigurations call starts (stdin: epoch lines).
    # Use -c (not a heredoc) so piped stdin reaches Python.
    python3 -c '
import sys
lines = [float(x.strip()) for x in sys.stdin if x.strip()]
if len(lines) < 2:
    print("0")
else:
    gaps = [lines[i + 1] - lines[i] for i in range(len(lines) - 1)]
    print(f"{sum(gaps) / len(gaps):.3f}")
'
}

bench_aiohttp_available() {
    python3 -c "import aiohttp" 2>/dev/null
}
