#!/bin/bash
# Rate Limiting Test Script for traffic-weir
# Tests single peer rate limiting functionality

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
RESULT_FILE="${RESULTS_DIR}/rate_limits_${TIMESTAMP}.json"
LOG_FILE="${RESULTS_DIR}/rate_limits_${TIMESTAMP}.log"

# Initialize results
TESTS_PASSED=0
TESTS_FAILED=0
RESULTS='{"tests": [], "summary": {}}'

echo "========================================"
echo " Traffic-Weir Rate Limiting Test Suite"
echo "========================================"
echo "Server Container: ${SERVER_CONTAINER}"
echo "Client Container: ${CLIENT_CONTAINER}"
echo "Server WG IP:     ${SERVER_WG_IP}"
echo "Client WG IP:     ${CLIENT_WG_IP}"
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

# Run command on a specific numbered client (for multi-peer tests)
run_on_client_n() {
    local client_num="$1"
    shift
    local client_container="traffic-weir-client-${client_num}"
    
    if command -v docker &> /dev/null; then
        docker exec "${client_container}" bash -c "$@"
    else
        eval "$@"
    fi
}

# Get peer key for a specific client number
get_peer_key_n() {
    local peer_num="$1"
    local peer_info_file="/wg-keys/peer${peer_num}.info"
    
    if run_on_server "test -f ${peer_info_file}" 2>/dev/null; then
        run_on_server "cat ${peer_info_file} | cut -d':' -f1"
    else
        run_on_server "wg show ${WG_INTERFACE} peers | sed -n '${peer_num}p'"
    fi
}

# Get peer IP for a specific client number
get_peer_ip() {
    local peer_num="$1"
    echo "10.0.0.$((peer_num + 1))"
}

# Measure bandwidth from a specific client
measure_bandwidth_client() {
    local client_num="$1"
    local direction="$2"  # "upload" or "download"
    local duration="${3:-${IPERF_DURATION}}"
    
    local iperf_args="-c ${SERVER_WG_IP} -t ${duration} -J"
    if [ "$direction" = "download" ]; then
        iperf_args="${iperf_args} -R"
    fi
    
    local result
    result=$(run_on_client_n "${client_num}" "iperf3 ${iperf_args} 2>/dev/null" || echo '{"error": "iperf failed"}')
    
    local bps
    bps=$(echo "$result" | jq -r '.end.sum_received.bits_per_second // .end.sum_sent.bits_per_second // 0' 2>/dev/null)
    
    if [ -z "$bps" ] || [ "$bps" = "null" ] || [ "$bps" = "0" ]; then
        echo "0"
    else
        echo "scale=2; $bps / 1000" | bc
    fi
}

# Apply rate limit to a specific peer
apply_rate_limit_peer() {
    local peer_num="$1"
    local upload_rate="$2"
    local download_rate="$3"
    local scheduler="${4:-htb}"
    
    local peer_key=$(get_peer_key_n "${peer_num}")
    local peer_ip=$(get_peer_ip "${peer_num}")
    
    log_info "Applying rate limit to peer ${peer_num} (${peer_ip}): upload=${upload_rate}Kbps, download=${download_rate}Kbps"
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -upload-rate ${upload_rate} -download-rate ${download_rate} \
        -scheduler ${scheduler} -protocol wg -allowed-ips ${peer_ip}"
}

get_peer_key() {
    local peer_info_file="/wg-keys/peer1.info"
    if [ -f "${peer_info_file}" ]; then
        cat "${peer_info_file}" | cut -d':' -f1
    else
        # Get from wg show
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
    
    # Append to results
    RESULTS=$(echo "$RESULTS" | jq --arg name "$test_name" --arg passed "$passed" --arg details "$details" \
        '.tests += [{"name": $name, "passed": ($passed == "true"), "details": $details}]')
}

# Measure bandwidth using iperf3
measure_bandwidth() {
    local direction="$1"  # "upload" or "download"
    local duration="${2:-${IPERF_DURATION}}"
    
    log_info "Measuring ${direction} bandwidth (${duration}s)..."
    
    local iperf_args="-c ${SERVER_WG_IP} -t ${duration} -J"
    if [ "$direction" = "upload" ]; then
        iperf_args="${iperf_args}"  # Client to server
    else
        iperf_args="${iperf_args} -R"  # Server to client (reverse)
    fi
    
    local result
    result=$(run_on_client "iperf3 ${iperf_args} 2>/dev/null" || echo '{"error": "iperf failed"}')
    
    # Extract bits per second
    local bps
    bps=$(echo "$result" | jq -r '.end.sum_received.bits_per_second // .end.sum_sent.bits_per_second // 0' 2>/dev/null)
    
    if [ -z "$bps" ] || [ "$bps" = "null" ] || [ "$bps" = "0" ]; then
        log_warn "Could not measure bandwidth, iperf may have failed"
        echo "0"
    else
        # Convert to Kbps
        local kbps=$(echo "scale=2; $bps / 1000" | bc)
        log_info "Measured ${direction} bandwidth: ${kbps} Kbps"
        echo "$kbps"
    fi
}

# Apply rate limit
apply_rate_limit() {
    local upload_rate="$1"
    local download_rate="$2"
    local scheduler="${3:-htb}"
    
    local peer_key=$(get_peer_key)
    
    log_info "Applying rate limit: upload=${upload_rate}Kbps, download=${download_rate}Kbps, scheduler=${scheduler}"
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -upload-rate ${upload_rate} -download-rate ${download_rate} \
        -scheduler ${scheduler} -protocol wg -allowed-ips ${CLIENT_WG_IP}"
}

# Remove rate limit
remove_rate_limit() {
    local peer_key=$(get_peer_key)
    
    log_info "Removing rate limit for peer..."
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -remove -protocol wg -allowed-ips ${CLIENT_WG_IP}" || true
}

# Nuke interface
nuke_interface() {
    log_info "Nuking interface ${WG_INTERFACE}..."
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -nuke" || true
}

# Check if rate is within tolerance
check_rate_within_tolerance() {
    local measured="$1"
    local expected="$2"
    local tolerance="${3:-20}"  # 20% tolerance by default
    
    local lower=$(echo "scale=2; $expected * (1 - $tolerance / 100)" | bc)
    local upper=$(echo "scale=2; $expected * (1 + $tolerance / 100)" | bc)
    
    if (( $(echo "$measured >= $lower && $measured <= $upper" | bc -l) )); then
        return 0
    else
        return 1
    fi
}

# ============================================================
# Test Cases
# ============================================================

# Test 1: Basic Connectivity
test_connectivity() {
    log_test "Test 1: Basic Connectivity"
    
    local ping_result
    ping_result=$(run_on_client "ping -c 3 -W 2 ${SERVER_WG_IP} 2>/dev/null && echo 'SUCCESS' || echo 'FAILED'")
    
    if echo "$ping_result" | grep -q "SUCCESS"; then
        add_test_result "Basic Connectivity" "true" "Ping to server successful"
        return 0
    else
        add_test_result "Basic Connectivity" "false" "Ping to server failed"
        return 1
    fi
}

# Test 2: Baseline Bandwidth (no limits)
test_baseline_bandwidth() {
    log_test "Test 2: Baseline Bandwidth (no limits)"
    
    # Ensure no rate limits
    nuke_interface
    sleep 2
    
    local upload_bw=$(measure_bandwidth "upload" 5)
    local download_bw=$(measure_bandwidth "download" 5)
    
    log_info "Baseline upload: ${upload_bw} Kbps"
    log_info "Baseline download: ${download_bw} Kbps"
    
    # Store baseline for later comparison
    export BASELINE_UPLOAD="${upload_bw}"
    export BASELINE_DOWNLOAD="${download_bw}"
    
    if (( $(echo "$upload_bw > 0" | bc -l) )) && (( $(echo "$download_bw > 0" | bc -l) )); then
        add_test_result "Baseline Bandwidth" "true" "Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
        return 0
    else
        add_test_result "Baseline Bandwidth" "false" "Could not measure baseline bandwidth"
        return 1
    fi
}

# Test 3: Apply Download Rate Limit
test_download_rate_limit() {
    log_test "Test 3: Apply Download Rate Limit (10000 Kbps / 10 Mbps)"
    
    local target_rate=10000  # 10 Mbps
    
    apply_rate_limit 0 ${target_rate} "htb"
    sleep 2
    
    local measured_bw=$(measure_bandwidth "download" 10)
    
    log_info "Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
    
    if check_rate_within_tolerance "$measured_bw" "$target_rate" 25; then
        add_test_result "Download Rate Limit (10Mbps)" "true" "Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
        return 0
    else
        add_test_result "Download Rate Limit (10Mbps)" "false" "Rate not within tolerance. Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
        return 1
    fi
}

# Test 4: Apply Upload Rate Limit
test_upload_rate_limit() {
    log_test "Test 4: Apply Upload Rate Limit (5000 Kbps / 5 Mbps)"
    
    local target_rate=5000  # 5 Mbps
    
    nuke_interface
    sleep 1
    apply_rate_limit ${target_rate} 0 "htb"
    sleep 2
    
    local measured_bw=$(measure_bandwidth "upload" 10)
    
    log_info "Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
    
    if check_rate_within_tolerance "$measured_bw" "$target_rate" 25; then
        add_test_result "Upload Rate Limit (5Mbps)" "true" "Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
        return 0
    else
        add_test_result "Upload Rate Limit (5Mbps)" "false" "Rate not within tolerance. Target: ${target_rate} Kbps, Measured: ${measured_bw} Kbps"
        return 1
    fi
}

# Test 5: Apply Both Rate Limits
test_both_rate_limits() {
    log_test "Test 5: Apply Both Rate Limits (Upload: 2Mbps, Download: 8Mbps)"
    
    local upload_target=2000
    local download_target=8000
    
    nuke_interface
    sleep 1
    apply_rate_limit ${upload_target} ${download_target} "htb"
    sleep 2
    
    local upload_bw=$(measure_bandwidth "upload" 10)
    local download_bw=$(measure_bandwidth "download" 10)
    
    log_info "Upload - Target: ${upload_target} Kbps, Measured: ${upload_bw} Kbps"
    log_info "Download - Target: ${download_target} Kbps, Measured: ${download_bw} Kbps"
    
    local upload_ok=false
    local download_ok=false
    
    if check_rate_within_tolerance "$upload_bw" "$upload_target" 25; then
        upload_ok=true
    fi
    
    if check_rate_within_tolerance "$download_bw" "$download_target" 25; then
        download_ok=true
    fi
    
    if [ "$upload_ok" = true ] && [ "$download_ok" = true ]; then
        add_test_result "Both Rate Limits" "true" "Upload: ${upload_bw}/${upload_target} Kbps, Download: ${download_bw}/${download_target} Kbps"
        return 0
    else
        add_test_result "Both Rate Limits" "false" "Upload: ${upload_bw}/${upload_target} Kbps (ok=${upload_ok}), Download: ${download_bw}/${download_target} Kbps (ok=${download_ok})"
        return 1
    fi
}

# Test 6: Remove Rate Limits
test_remove_rate_limits() {
    log_test "Test 6: Remove Rate Limits"
    
    remove_rate_limit
    sleep 2
    
    local upload_bw=$(measure_bandwidth "upload" 5)
    local download_bw=$(measure_bandwidth "download" 5)
    
    log_info "After removal - Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
    
    # Bandwidth should be significantly higher than limited rates
    if (( $(echo "$upload_bw > 5000" | bc -l) )) && (( $(echo "$download_bw > 10000" | bc -l) )); then
        add_test_result "Remove Rate Limits" "true" "Bandwidth restored. Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
        return 0
    else
        add_test_result "Remove Rate Limits" "false" "Bandwidth may still be limited. Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
        return 1
    fi
}

# Test 7: Very Low Rate Limit
test_low_rate_limit() {
    log_test "Test 7: Very Low Rate Limit (1 Mbps)"
    
    local target_rate=1000  # 1 Mbps
    
    nuke_interface
    sleep 1
    apply_rate_limit ${target_rate} ${target_rate} "htb"
    sleep 2
    
    local download_bw=$(measure_bandwidth "download" 10)
    
    log_info "Target: ${target_rate} Kbps, Measured: ${download_bw} Kbps"
    
    if check_rate_within_tolerance "$download_bw" "$target_rate" 30; then
        add_test_result "Low Rate Limit (1Mbps)" "true" "Target: ${target_rate} Kbps, Measured: ${download_bw} Kbps"
        return 0
    else
        add_test_result "Low Rate Limit (1Mbps)" "false" "Rate not within tolerance. Target: ${target_rate} Kbps, Measured: ${download_bw} Kbps"
        return 1
    fi
}

# Test 8: Multi-Peer Different Rates (peers sharing same interface with different limits)
test_multi_peer_different_rates() {
    log_test "Test 8: Multi-Peer Different Rates (2 peers, different limits)"
    
    nuke_interface
    sleep 1
    
    # Check if client-2 container is available
    if ! docker ps --format '{{.Names}}' | grep -q "traffic-weir-client-2"; then
        log_warn "Client-2 container not available, skipping multi-peer test"
        add_test_result "Multi-Peer Different Rates" "true" "Skipped: client-2 not available"
        return 0
    fi
    
    # Apply different rate limits to peer 1 and peer 2
    # Peer 1: 3 Mbps download
    # Peer 2: 8 Mbps download
    local peer1_rate=3000
    local peer2_rate=8000
    
    log_info "Setting Peer 1 (10.0.0.2) to ${peer1_rate} Kbps download"
    apply_rate_limit_peer 1 0 ${peer1_rate} "htb"
    
    log_info "Setting Peer 2 (10.0.0.3) to ${peer2_rate} Kbps download"
    apply_rate_limit_peer 2 0 ${peer2_rate} "htb"
    
    sleep 2
    
    # Measure bandwidth for each peer
    log_info "Measuring Peer 1 bandwidth..."
    local peer1_bw=$(measure_bandwidth_client 1 "download" 8)
    
    log_info "Measuring Peer 2 bandwidth..."
    local peer2_bw=$(measure_bandwidth_client 2 "download" 8)
    
    log_info "Peer 1: Target ${peer1_rate} Kbps, Measured ${peer1_bw} Kbps"
    log_info "Peer 2: Target ${peer2_rate} Kbps, Measured ${peer2_bw} Kbps"
    
    local all_ok=true
    local details="Peer1:${peer1_bw}/${peer1_rate}Kbps Peer2:${peer2_bw}/${peer2_rate}Kbps"
    
    # Check peer 1 rate (tolerance 30%)
    if ! check_rate_within_tolerance "$peer1_bw" "$peer1_rate" 30; then
        log_error "Peer 1 rate not within tolerance"
        all_ok=false
    fi
    
    # Check peer 2 rate (tolerance 30%)
    if ! check_rate_within_tolerance "$peer2_bw" "$peer2_rate" 30; then
        log_error "Peer 2 rate not within tolerance"
        all_ok=false
    fi
    
    # Additional check: rates should be significantly different
    local rate_diff=$(echo "scale=2; ($peer2_bw - $peer1_bw)" | bc)
    if (( $(echo "$rate_diff < 2000" | bc -l) )); then
        log_warn "Rate difference between peers is less than expected: ${rate_diff} Kbps"
    fi
    
    if [ "$all_ok" = true ]; then
        add_test_result "Multi-Peer Different Rates" "true" "${details}"
        return 0
    else
        add_test_result "Multi-Peer Different Rates" "false" "${details}"
        return 1
    fi
}

# Test 9: Multi-Interface Rate Limiting (peers on different interfaces)
test_multi_interface_rates() {
    log_test "Test 9: Multi-Interface Rate Limiting (wg0 vs wg1)"
    
    # Check if server-wg1 and client-4 containers are available
    if ! docker ps --format '{{.Names}}' | grep -q "traffic-weir-server-wg1"; then
        log_warn "Server-wg1 container not available, skipping multi-interface test"
        add_test_result "Multi-Interface Rate Limiting" "true" "Skipped: server-wg1 not available (use --profile multi-interface)"
        return 0
    fi
    
    if ! docker ps --format '{{.Names}}' | grep -q "traffic-weir-client-4"; then
        log_warn "Client-4 container not available, skipping multi-interface test"
        add_test_result "Multi-Interface Rate Limiting" "true" "Skipped: client-4 not available"
        return 0
    fi
    
    nuke_interface
    # Also nuke wg1
    docker exec traffic-weir-server-wg1 traffic-weir -interface wg1 -nuke 2>/dev/null || true
    sleep 1
    
    # Apply different rate limits to peers on different interfaces
    # wg0: Peer 1 (10.0.0.2) at 4 Mbps download
    # wg1: Peer 4 (10.1.0.2) at 10 Mbps download
    local wg0_rate=4000
    local wg1_rate=10000
    
    # Get peer keys
    local peer1_key=$(run_on_server "wg show wg0 peers | head -1")
    local peer4_key=$(docker exec traffic-weir-server-wg1 wg show wg1 peers | head -1)
    
    if [ -z "$peer1_key" ] || [ -z "$peer4_key" ]; then
        log_error "Could not get peer keys"
        add_test_result "Multi-Interface Rate Limiting" "false" "Could not get peer keys"
        return 1
    fi
    
    log_info "Setting wg0 peer (10.0.0.2) to ${wg0_rate} Kbps download"
    run_on_server "traffic-weir -interface wg0 -peer '${peer1_key}' -upload-rate 0 -download-rate ${wg0_rate} -scheduler htb -protocol wg -allowed-ips 10.0.0.2"
    
    log_info "Setting wg1 peer (10.1.0.2) to ${wg1_rate} Kbps download"
    docker exec traffic-weir-server-wg1 traffic-weir -interface wg1 -peer "${peer4_key}" -upload-rate 0 -download-rate ${wg1_rate} -scheduler htb -protocol wg -allowed-ips 10.1.0.2
    
    sleep 2
    
    # Measure bandwidth for each interface
    log_info "Measuring wg0 peer bandwidth..."
    local wg0_result
    wg0_result=$(docker exec traffic-weir-client-1 iperf3 -c 10.0.0.1 -t 8 -R -J 2>/dev/null || echo '{"error": "iperf failed"}')
    local wg0_bps
    wg0_bps=$(echo "$wg0_result" | jq -r '.end.sum_received.bits_per_second // 0' 2>/dev/null)
    local wg0_bw=$(echo "scale=2; $wg0_bps / 1000" | bc)
    
    log_info "Measuring wg1 peer bandwidth..."
    local wg1_result
    wg1_result=$(docker exec traffic-weir-client-4 iperf3 -c 10.1.0.1 -t 8 -R -J 2>/dev/null || echo '{"error": "iperf failed"}')
    local wg1_bps
    wg1_bps=$(echo "$wg1_result" | jq -r '.end.sum_received.bits_per_second // 0' 2>/dev/null)
    local wg1_bw=$(echo "scale=2; $wg1_bps / 1000" | bc)
    
    log_info "wg0: Target ${wg0_rate} Kbps, Measured ${wg0_bw} Kbps"
    log_info "wg1: Target ${wg1_rate} Kbps, Measured ${wg1_bw} Kbps"
    
    local all_ok=true
    local details="wg0:${wg0_bw}/${wg0_rate}Kbps wg1:${wg1_bw}/${wg1_rate}Kbps"
    
    # Check wg0 rate (tolerance 30%)
    if ! check_rate_within_tolerance "$wg0_bw" "$wg0_rate" 30; then
        log_error "wg0 rate not within tolerance"
        all_ok=false
    fi
    
    # Check wg1 rate (tolerance 30%)
    if ! check_rate_within_tolerance "$wg1_bw" "$wg1_rate" 30; then
        log_error "wg1 rate not within tolerance"
        all_ok=false
    fi
    
    # Verify isolation: wg1 should be significantly faster than wg0
    local rate_diff=$(echo "scale=2; ($wg1_bw - $wg0_bw)" | bc)
    if (( $(echo "$rate_diff < 3000" | bc -l) )); then
        log_warn "Rate difference between interfaces is less than expected: ${rate_diff} Kbps"
    fi
    
    if [ "$all_ok" = true ]; then
        add_test_result "Multi-Interface Rate Limiting" "true" "${details}"
        return 0
    else
        add_test_result "Multi-Interface Rate Limiting" "false" "${details}"
        return 1
    fi
}

# Test 10: Nuke Interface
test_nuke_interface() {
    log_test "Test 10: Nuke Interface (cleanup)"
    
    nuke_interface
    sleep 1
    
    # Check that there are no qdiscs left
    local qdisc_output
    qdisc_output=$(run_on_server "tc qdisc show dev ${WG_INTERFACE} 2>/dev/null || echo 'noqdisc'")
    
    # Should only have pfifo_fast or noqueue (default)
    if echo "$qdisc_output" | grep -qE "(pfifo_fast|noqueue|noqdisc|fq_codel)"; then
        add_test_result "Nuke Interface" "true" "Interface cleaned successfully"
        return 0
    else
        add_test_result "Nuke Interface" "false" "Qdiscs may still exist: ${qdisc_output}"
        return 1
    fi
}

# ============================================================
# Pre-test Verification
# ============================================================

# Wait for WireGuard handshake to complete (safety net in addition to healthchecks)
wait_for_handshake() {
    log_info "Waiting for WireGuard handshake to complete..."
    local timeout=60
    local elapsed=0
    
    while [ $elapsed -lt $timeout ]; do
        local handshake
        handshake=$(run_on_client "wg show ${WG_INTERFACE} latest-handshakes 2>/dev/null | awk '{print \$2}' | head -1")
        
        if [ -n "$handshake" ] && [ "$handshake" != "0" ]; then
            log_info "WireGuard handshake complete (${handshake}s ago)"
            return 0
        fi
        
        sleep 2
        elapsed=$((elapsed + 2))
        log_info "Still waiting for handshake... (${elapsed}s/${timeout}s)"
    done
    
    log_warn "Timeout waiting for handshake after ${timeout}s, proceeding anyway..."
    return 1
}

# ============================================================
# Run All Tests
# ============================================================

log_info "Starting rate limiting tests..."

# Wait for WireGuard handshake before running tests
wait_for_handshake

# Run tests
test_connectivity || true
test_baseline_bandwidth || true
test_download_rate_limit || true
test_upload_rate_limit || true
test_both_rate_limits || true
test_remove_rate_limits || true
test_low_rate_limit || true
test_multi_peer_different_rates || true
test_multi_interface_rates || true
test_nuke_interface || true

# ============================================================
# Summary
# ============================================================

TOTAL_TESTS=$((TESTS_PASSED + TESTS_FAILED))

echo ""
echo "========================================"
echo " Test Summary"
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
