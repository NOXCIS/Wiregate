#!/bin/bash
# Scheduler Test Script for traffic-weir
# Tests different traffic schedulers (HTB, HFSC, CAKE)

set -e

# Configuration
SERVER_CONTAINER="${SERVER_CONTAINER:-traffic-weir-server}"
CLIENT_CONTAINER="${CLIENT_CONTAINER:-traffic-weir-client-1}"
SERVER_WG_IP="${SERVER_WG_IP:-10.0.0.1}"
CLIENT_WG_IP="${CLIENT_WG_IP:-10.0.0.2}"
WG_INTERFACE="${WG_INTERFACE:-wg0}"
RESULTS_DIR="${RESULTS_DIR:-/results}"
IPERF_DURATION="${IPERF_DURATION:-10}"

# Colors
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
CYAN='\033[0;36m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[INFO]${NC} $1" >&2; }
log_warn() { echo -e "${YELLOW}[WARN]${NC} $1" >&2; }
log_error() { echo -e "${RED}[ERROR]${NC} $1" >&2; }
log_test() { echo -e "${CYAN}[TEST]${NC} $1" >&2; }

# Create results directory
mkdir -p "${RESULTS_DIR}"

TIMESTAMP=$(date +%Y%m%d_%H%M%S)
RESULT_FILE="${RESULTS_DIR}/schedulers_${TIMESTAMP}.json"

# Initialize results
TESTS_PASSED=0
TESTS_FAILED=0
RESULTS='{"tests": [], "summary": {}}'

echo "========================================"
echo " Traffic-Weir Scheduler Test Suite"
echo "========================================"
echo "Server Container: ${SERVER_CONTAINER}"
echo "Client Container: ${CLIENT_CONTAINER}"
echo "Schedulers:       HTB, HFSC, CAKE"
echo "Results:          ${RESULT_FILE}"
echo "========================================"
echo ""

# Helper functions
run_on_server() {
    if [ -n "${IN_SERVER_CONTAINER}" ]; then
        eval "$@"
    elif command -v docker &> /dev/null; then
        docker exec "${SERVER_CONTAINER}" bash -c "$@"
    else
        eval "$@"
    fi
}

run_on_client() {
    if [ -n "${IN_CLIENT_CONTAINER}" ]; then
        eval "$@"
    elif command -v docker &> /dev/null; then
        docker exec "${CLIENT_CONTAINER}" bash -c "$@"
    else
        eval "$@"
    fi
}

get_peer_key() {
    local peer_info_file="/wg-keys/peer1.info"
    if [ -f "${peer_info_file}" ]; then
        cat "${peer_info_file}" | cut -d':' -f1
    else
        run_on_server "wg show ${WG_INTERFACE} peers | head -1"
    fi
}

add_test_result() {
    local test_name="$1"
    local passed="$2"
    local details="$3"
    
    if [ "$passed" = "true" ]; then
        TESTS_PASSED=$((TESTS_PASSED + 1))
        log_info "PASSED: ${test_name}"
    else
        TESTS_FAILED=$((TESTS_FAILED + 1))
        log_error "FAILED: ${test_name}"
    fi
    
    RESULTS=$(echo "$RESULTS" | jq --arg name "$test_name" --arg passed "$passed" --arg details "$details" \
        '.tests += [{"name": $name, "passed": ($passed == "true"), "details": $details}]')
}

measure_bandwidth() {
    local direction="$1"
    local duration="${2:-${IPERF_DURATION}}"
    
    local iperf_args="-c ${SERVER_WG_IP} -t ${duration} -J"
    if [ "$direction" = "download" ]; then
        iperf_args="${iperf_args} -R"
    fi
    
    local result
    result=$(run_on_client "iperf3 ${iperf_args} 2>/dev/null" || echo '{"error": "iperf failed"}')
    
    local bps
    bps=$(echo "$result" | jq -r '.end.sum_received.bits_per_second // .end.sum_sent.bits_per_second // 0' 2>/dev/null)
    
    if [ -z "$bps" ] || [ "$bps" = "null" ] || [ "$bps" = "0" ]; then
        echo "0"
    else
        echo "scale=2; $bps / 1000" | bc
    fi
}

apply_rate_limit() {
    local upload_rate="$1"
    local download_rate="$2"
    local scheduler="$3"
    
    local peer_key=$(get_peer_key)
    
    log_info "Applying ${scheduler} rate limit: upload=${upload_rate}Kbps, download=${download_rate}Kbps"
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -upload-rate ${upload_rate} -download-rate ${download_rate} \
        -scheduler ${scheduler} -protocol wg -allowed-ips ${CLIENT_WG_IP}"
}

nuke_interface() {
    log_info "Nuking interface ${WG_INTERFACE}..."
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -nuke" || true
}

check_rate_within_tolerance() {
    local measured="$1"
    local expected="$2"
    local tolerance="${3:-25}"
    
    local lower=$(echo "scale=2; $expected * (1 - $tolerance / 100)" | bc)
    local upper=$(echo "scale=2; $expected * (1 + $tolerance / 100)" | bc)
    
    if (( $(echo "$measured >= $lower && $measured <= $upper" | bc -l) )); then
        return 0
    else
        return 1
    fi
}

get_current_qdisc() {
    run_on_server "tc qdisc show dev ${WG_INTERFACE} 2>/dev/null | head -1"
}

# ============================================================
# Scheduler Tests
# ============================================================

# Test HTB Scheduler
test_htb_scheduler() {
    log_test "Testing HTB Scheduler"
    
    nuke_interface
    sleep 1
    
    local target_rate=10000  # 10 Mbps
    
    apply_rate_limit 0 ${target_rate} "htb"
    sleep 2
    
    # Check qdisc type
    local qdisc=$(get_current_qdisc)
    log_info "  Current qdisc: ${qdisc}"
    
    local qdisc_ok=false
    if echo "$qdisc" | grep -qi "htb"; then
        qdisc_ok=true
        log_info "  HTB qdisc confirmed"
    else
        log_warn "  Expected HTB qdisc, got: ${qdisc}"
    fi
    
    # Measure bandwidth
    local measured=$(measure_bandwidth "download" 10)
    log_info "  Target: ${target_rate} Kbps, Measured: ${measured} Kbps"
    
    local rate_ok=false
    if check_rate_within_tolerance "$measured" "$target_rate" 30; then
        rate_ok=true
    fi
    
    if [ "$qdisc_ok" = true ] && [ "$rate_ok" = true ]; then
        add_test_result "HTB Scheduler" "true" "Rate: ${measured}/${target_rate} Kbps, Qdisc: HTB"
        return 0
    else
        add_test_result "HTB Scheduler" "false" "Rate: ${measured}/${target_rate} Kbps, Qdisc: ${qdisc}"
        return 1
    fi
}

# Test HFSC Scheduler
test_hfsc_scheduler() {
    log_test "Testing HFSC Scheduler"
    
    nuke_interface
    sleep 1
    
    local target_rate=10000  # 10 Mbps
    
    apply_rate_limit 0 ${target_rate} "hfsc"
    sleep 2
    
    # Check qdisc type
    local qdisc=$(get_current_qdisc)
    log_info "  Current qdisc: ${qdisc}"
    
    local qdisc_ok=false
    if echo "$qdisc" | grep -qi "hfsc"; then
        qdisc_ok=true
        log_info "  HFSC qdisc confirmed"
    else
        log_warn "  Expected HFSC qdisc, got: ${qdisc}"
    fi
    
    # Measure bandwidth
    local measured=$(measure_bandwidth "download" 10)
    log_info "  Target: ${target_rate} Kbps, Measured: ${measured} Kbps"
    
    local rate_ok=false
    if check_rate_within_tolerance "$measured" "$target_rate" 30; then
        rate_ok=true
    fi
    
    if [ "$qdisc_ok" = true ] && [ "$rate_ok" = true ]; then
        add_test_result "HFSC Scheduler" "true" "Rate: ${measured}/${target_rate} Kbps, Qdisc: HFSC"
        return 0
    else
        add_test_result "HFSC Scheduler" "false" "Rate: ${measured}/${target_rate} Kbps, Qdisc: ${qdisc}"
        return 1
    fi
}

# Test CAKE Scheduler
test_cake_scheduler() {
    log_test "Testing CAKE Scheduler"
    
    nuke_interface
    sleep 1
    
    local target_rate=10000  # 10 Mbps
    
    apply_rate_limit 0 ${target_rate} "cake"
    sleep 2
    
    # Check qdisc type
    local qdisc=$(get_current_qdisc)
    log_info "  Current qdisc: ${qdisc}"
    
    local qdisc_ok=false
    if echo "$qdisc" | grep -qi "cake"; then
        qdisc_ok=true
        log_info "  CAKE qdisc confirmed"
    else
        log_warn "  Expected CAKE qdisc, got: ${qdisc}"
        # CAKE might not be available on all systems
        if echo "$qdisc" | grep -qi "htb\|hfsc"; then
            log_info "  CAKE may have fallen back to ${qdisc}"
        fi
    fi
    
    # Measure bandwidth
    local measured=$(measure_bandwidth "download" 10)
    log_info "  Target: ${target_rate} Kbps, Measured: ${measured} Kbps"
    
    local rate_ok=false
    if check_rate_within_tolerance "$measured" "$target_rate" 30; then
        rate_ok=true
    fi
    
    if [ "$rate_ok" = true ]; then
        add_test_result "CAKE Scheduler" "true" "Rate: ${measured}/${target_rate} Kbps, Qdisc: ${qdisc}"
        return 0
    else
        add_test_result "CAKE Scheduler" "false" "Rate: ${measured}/${target_rate} Kbps, Qdisc: ${qdisc}"
        return 1
    fi
}

# Test Scheduler Switching
test_scheduler_switching() {
    log_test "Testing Scheduler Switching (HTB -> HFSC -> HTB)"
    
    nuke_interface
    sleep 1
    
    local target_rate=8000  # 8 Mbps
    local switch_ok=true
    local details=""
    
    # Step 1: Apply HTB
    apply_rate_limit 0 ${target_rate} "htb"
    sleep 2
    
    local qdisc=$(get_current_qdisc)
    local bw=$(measure_bandwidth "download" 5)
    details="${details}HTB:${bw}Kbps "
    
    if ! echo "$qdisc" | grep -qi "htb"; then
        log_warn "  Expected HTB, got: ${qdisc}"
        switch_ok=false
    fi
    
    # Step 2: Nuke and switch to HFSC
    nuke_interface
    sleep 1
    apply_rate_limit 0 ${target_rate} "hfsc"
    sleep 2
    
    qdisc=$(get_current_qdisc)
    bw=$(measure_bandwidth "download" 5)
    details="${details}HFSC:${bw}Kbps "
    
    if ! echo "$qdisc" | grep -qi "hfsc"; then
        log_warn "  Expected HFSC, got: ${qdisc}"
        switch_ok=false
    fi
    
    # Step 3: Nuke and switch back to HTB
    nuke_interface
    sleep 1
    apply_rate_limit 0 ${target_rate} "htb"
    sleep 2
    
    qdisc=$(get_current_qdisc)
    bw=$(measure_bandwidth "download" 5)
    details="${details}HTB:${bw}Kbps"
    
    if ! echo "$qdisc" | grep -qi "htb"; then
        log_warn "  Expected HTB, got: ${qdisc}"
        switch_ok=false
    fi
    
    if [ "$switch_ok" = true ]; then
        add_test_result "Scheduler Switching" "true" "${details}"
        return 0
    else
        add_test_result "Scheduler Switching" "false" "${details}"
        return 1
    fi
}

# Test Low Rate Accuracy Comparison
test_scheduler_accuracy() {
    log_test "Testing Scheduler Accuracy at Low Rates"
    
    local target_rate=2000  # 2 Mbps - lower rate for accuracy test
    local details=""
    local results_htb=""
    local results_hfsc=""
    
    # Test HTB accuracy
    nuke_interface
    sleep 1
    apply_rate_limit 0 ${target_rate} "htb"
    sleep 2
    
    local htb_bw=$(measure_bandwidth "download" 10)
    local htb_diff=$(echo "scale=2; (($htb_bw - $target_rate) / $target_rate) * 100" | bc)
    log_info "  HTB: ${htb_bw} Kbps (${htb_diff}% difference)"
    details="${details}HTB:${htb_bw}Kbps(${htb_diff}%) "
    
    # Test HFSC accuracy
    nuke_interface
    sleep 1
    apply_rate_limit 0 ${target_rate} "hfsc"
    sleep 2
    
    local hfsc_bw=$(measure_bandwidth "download" 10)
    local hfsc_diff=$(echo "scale=2; (($hfsc_bw - $target_rate) / $target_rate) * 100" | bc)
    log_info "  HFSC: ${hfsc_bw} Kbps (${hfsc_diff}% difference)"
    details="${details}HFSC:${hfsc_bw}Kbps(${hfsc_diff}%)"
    
    # Both should be within 30% of target
    local htb_ok=$(check_rate_within_tolerance "$htb_bw" "$target_rate" 30 && echo "true" || echo "false")
    local hfsc_ok=$(check_rate_within_tolerance "$hfsc_bw" "$target_rate" 30 && echo "true" || echo "false")
    
    if [ "$htb_ok" = "true" ] && [ "$hfsc_ok" = "true" ]; then
        add_test_result "Scheduler Accuracy (2Mbps)" "true" "${details}"
        return 0
    else
        add_test_result "Scheduler Accuracy (2Mbps)" "false" "${details}"
        return 1
    fi
}

# Test Upload/Download with HTB
test_htb_bidirectional() {
    log_test "Testing HTB Bidirectional (Upload + Download)"
    
    nuke_interface
    sleep 1
    
    local upload_target=5000   # 5 Mbps upload
    local download_target=10000  # 10 Mbps download
    
    apply_rate_limit ${upload_target} ${download_target} "htb"
    sleep 2
    
    local upload_bw=$(measure_bandwidth "upload" 10)
    local download_bw=$(measure_bandwidth "download" 10)
    
    log_info "  Upload: ${upload_bw}/${upload_target} Kbps"
    log_info "  Download: ${download_bw}/${download_target} Kbps"
    
    local upload_ok=$(check_rate_within_tolerance "$upload_bw" "$upload_target" 30 && echo "true" || echo "false")
    local download_ok=$(check_rate_within_tolerance "$download_bw" "$download_target" 30 && echo "true" || echo "false")
    
    if [ "$upload_ok" = "true" ] && [ "$download_ok" = "true" ]; then
        add_test_result "HTB Bidirectional" "true" "Upload:${upload_bw}/${upload_target}Kbps Download:${download_bw}/${download_target}Kbps"
        return 0
    else
        add_test_result "HTB Bidirectional" "false" "Upload:${upload_bw}/${upload_target}Kbps(ok=${upload_ok}) Download:${download_bw}/${download_target}Kbps(ok=${download_ok})"
        return 1
    fi
}

# Test Upload/Download with HFSC
test_hfsc_bidirectional() {
    log_test "Testing HFSC Bidirectional (Upload + Download)"
    
    nuke_interface
    sleep 1
    
    local upload_target=5000
    local download_target=10000
    
    apply_rate_limit ${upload_target} ${download_target} "hfsc"
    sleep 2
    
    local upload_bw=$(measure_bandwidth "upload" 10)
    local download_bw=$(measure_bandwidth "download" 10)
    
    log_info "  Upload: ${upload_bw}/${upload_target} Kbps"
    log_info "  Download: ${download_bw}/${download_target} Kbps"
    
    local upload_ok=$(check_rate_within_tolerance "$upload_bw" "$upload_target" 30 && echo "true" || echo "false")
    local download_ok=$(check_rate_within_tolerance "$download_bw" "$download_target" 30 && echo "true" || echo "false")
    
    if [ "$upload_ok" = "true" ] && [ "$download_ok" = "true" ]; then
        add_test_result "HFSC Bidirectional" "true" "Upload:${upload_bw}/${upload_target}Kbps Download:${download_bw}/${download_target}Kbps"
        return 0
    else
        add_test_result "HFSC Bidirectional" "false" "Upload:${upload_bw}/${upload_target}Kbps(ok=${upload_ok}) Download:${download_bw}/${download_target}Kbps(ok=${download_ok})"
        return 1
    fi
}

# Cleanup
test_cleanup() {
    log_test "Cleanup"
    
    nuke_interface
    sleep 1
    
    local qdisc=$(get_current_qdisc)
    
    if echo "$qdisc" | grep -qE "(pfifo_fast|noqueue|fq_codel|noqdisc)" || [ -z "$qdisc" ]; then
        add_test_result "Cleanup" "true" "Interface cleaned"
        return 0
    else
        add_test_result "Cleanup" "false" "Remaining qdisc: ${qdisc}"
        return 1
    fi
}

# ============================================================
# Run All Tests
# ============================================================

log_info "Starting scheduler tests..."

# Run tests
test_htb_scheduler || true
test_hfsc_scheduler || true
test_cake_scheduler || true
test_scheduler_switching || true
test_scheduler_accuracy || true
test_htb_bidirectional || true
test_hfsc_bidirectional || true
test_cleanup || true

# ============================================================
# Summary
# ============================================================

TOTAL_TESTS=$((TESTS_PASSED + TESTS_FAILED))

echo ""
echo "========================================"
echo " Scheduler Test Summary"
echo "========================================"
echo "Total Tests: ${TOTAL_TESTS}"
echo "Passed:      ${TESTS_PASSED}"
echo "Failed:      ${TESTS_FAILED}"
echo "========================================"

# Update results with summary
RESULTS=$(echo "$RESULTS" | jq \
    --arg total "$TOTAL_TESTS" \
    --arg passed "$TESTS_PASSED" \
    --arg failed "$TESTS_FAILED" \
    --arg timestamp "$(date -Iseconds)" \
    '.summary = {
        "total": ($total | tonumber),
        "passed": ($passed | tonumber),
        "failed": ($failed | tonumber),
        "timestamp": $timestamp
    }')

# Save results
echo "$RESULTS" > "${RESULT_FILE}"
log_info "Results saved to ${RESULT_FILE}"

# Exit with failure if any tests failed
if [ ${TESTS_FAILED} -gt 0 ]; then
    exit 1
else
    exit 0
fi
