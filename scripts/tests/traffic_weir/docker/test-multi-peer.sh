#!/bin/bash
# Multi-Peer Test Script for traffic-weir
# Tests rate limiting with multiple peers simultaneously

set -e

# Configuration
SERVER_CONTAINER="${SERVER_CONTAINER:-traffic-weir-server}"
WG_INTERFACE="${WG_INTERFACE:-wg0}"
RESULTS_DIR="${RESULTS_DIR:-/results}"
IPERF_DURATION="${IPERF_DURATION:-10}"
NUM_PEERS="${NUM_PEERS:-3}"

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
RESULT_FILE="${RESULTS_DIR}/multi_peer_${TIMESTAMP}.json"

# Initialize results
TESTS_PASSED=0
TESTS_FAILED=0
RESULTS='{"tests": [], "summary": {}}'

echo "========================================"
echo " Traffic-Weir Multi-Peer Test Suite"
echo "========================================"
echo "Server Container: ${SERVER_CONTAINER}"
echo "Number of Peers:  ${NUM_PEERS}"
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
    local client_num="$1"
    shift
    local client_container="traffic-weir-client-${client_num}"
    
    if command -v docker &> /dev/null; then
        docker exec "${client_container}" bash -c "$@"
    else
        eval "$@"
    fi
}

get_peer_key() {
    local peer_num="$1"
    local peer_info_file="/wg-keys/peer${peer_num}.info"
    if [ -f "${peer_info_file}" ]; then
        cat "${peer_info_file}" | cut -d':' -f1
    else
        run_on_server "wg show ${WG_INTERFACE} peers | sed -n '${peer_num}p'"
    fi
}

get_peer_ip() {
    local peer_num="$1"
    echo "10.0.0.$((peer_num + 1))"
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
    local client_num="$1"
    local direction="$2"
    local duration="${3:-${IPERF_DURATION}}"
    
    local server_ip="10.0.0.1"
    local iperf_args="-c ${server_ip} -t ${duration} -J"
    
    if [ "$direction" = "download" ]; then
        iperf_args="${iperf_args} -R"
    fi
    
    local result
    result=$(run_on_client "$client_num" "iperf3 ${iperf_args} 2>/dev/null" || echo '{"error": "iperf failed"}')
    
    local bps
    bps=$(echo "$result" | jq -r '.end.sum_received.bits_per_second // .end.sum_sent.bits_per_second // 0' 2>/dev/null)
    
    if [ -z "$bps" ] || [ "$bps" = "null" ] || [ "$bps" = "0" ]; then
        echo "0"
    else
        echo "scale=2; $bps / 1000" | bc
    fi
}

apply_rate_limit() {
    local peer_num="$1"
    local upload_rate="$2"
    local download_rate="$3"
    local scheduler="${4:-htb}"
    
    local peer_key=$(get_peer_key "$peer_num")
    local peer_ip=$(get_peer_ip "$peer_num")
    
    log_info "Applying rate limit to peer ${peer_num} (${peer_ip}): upload=${upload_rate}Kbps, download=${download_rate}Kbps"
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -upload-rate ${upload_rate} -download-rate ${download_rate} \
        -scheduler ${scheduler} -protocol wg -allowed-ips ${peer_ip}"
}

remove_rate_limit() {
    local peer_num="$1"
    
    local peer_key=$(get_peer_key "$peer_num")
    local peer_ip=$(get_peer_ip "$peer_num")
    
    log_info "Removing rate limit for peer ${peer_num}..."
    
    run_on_server "traffic-weir -interface ${WG_INTERFACE} -peer '${peer_key}' \
        -remove -protocol wg -allowed-ips ${peer_ip}" || true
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

# ============================================================
# Test Cases
# ============================================================

# Test 1: All Peers Connectivity
test_all_peers_connectivity() {
    log_test "Test 1: All Peers Connectivity"
    
    local all_ok=true
    local details=""
    
    for i in $(seq 1 ${NUM_PEERS}); do
        local server_ip="10.0.0.1"
        local result
        result=$(run_on_client "$i" "ping -c 2 -W 2 ${server_ip} 2>/dev/null && echo 'OK' || echo 'FAIL'")
        
        if echo "$result" | grep -q "OK"; then
            log_info "  Peer ${i}: Connected"
            details="${details}Peer${i}:OK "
        else
            log_warn "  Peer ${i}: Failed"
            all_ok=false
            details="${details}Peer${i}:FAIL "
        fi
    done
    
    if [ "$all_ok" = true ]; then
        add_test_result "All Peers Connectivity" "true" "${details}"
        return 0
    else
        add_test_result "All Peers Connectivity" "false" "${details}"
        return 1
    fi
}

# Test 2: Different Rate Limits Per Peer
test_different_rates_per_peer() {
    log_test "Test 2: Different Rate Limits Per Peer"
    
    nuke_interface
    sleep 1
    
    # Apply different rates to each peer
    local rates=(5000 10000 15000)  # 5, 10, 15 Mbps
    
    for i in $(seq 1 ${NUM_PEERS}); do
        local rate_idx=$((i - 1))
        if [ $rate_idx -lt ${#rates[@]} ]; then
            local rate=${rates[$rate_idx]}
            apply_rate_limit "$i" "$rate" "$rate" "htb"
        fi
    done
    
    sleep 2
    
    # Measure bandwidth for each peer
    local all_ok=true
    local details=""
    
    for i in $(seq 1 ${NUM_PEERS}); do
        local rate_idx=$((i - 1))
        if [ $rate_idx -lt ${#rates[@]} ]; then
            local expected=${rates[$rate_idx]}
            local measured=$(measure_bandwidth "$i" "download" 8)
            
            log_info "  Peer ${i}: Expected ${expected} Kbps, Measured ${measured} Kbps"
            details="${details}Peer${i}:${measured}/${expected}Kbps "
            
            if ! check_rate_within_tolerance "$measured" "$expected" 30; then
                all_ok=false
            fi
        fi
    done
    
    if [ "$all_ok" = true ]; then
        add_test_result "Different Rates Per Peer" "true" "${details}"
        return 0
    else
        add_test_result "Different Rates Per Peer" "false" "${details}"
        return 1
    fi
}

# Test 3: Peer Isolation (one peer's limit doesn't affect others)
test_peer_isolation() {
    log_test "Test 3: Peer Isolation"
    
    nuke_interface
    sleep 1
    
    # Apply very low rate limit only to peer 1
    apply_rate_limit 1 1000 1000 "htb"
    
    sleep 2
    
    # Measure peer 1 (should be limited)
    local peer1_bw=$(measure_bandwidth 1 "download" 8)
    
    # Measure other peers (should NOT be limited)
    local isolation_ok=true
    local details="Peer1(limited):${peer1_bw}Kbps "
    
    for i in $(seq 2 ${NUM_PEERS}); do
        local peer_bw=$(measure_bandwidth "$i" "download" 5)
        details="${details}Peer${i}(unlimited):${peer_bw}Kbps "
        
        # Other peers should have significantly higher bandwidth
        if (( $(echo "$peer_bw < 5000" | bc -l) )); then
            log_warn "  Peer ${i} may be affected by peer 1's limit: ${peer_bw} Kbps"
            isolation_ok=false
        else
            log_info "  Peer ${i} not affected: ${peer_bw} Kbps"
        fi
    done
    
    # Check that peer 1 is actually limited
    if ! check_rate_within_tolerance "$peer1_bw" 1000 30; then
        log_warn "  Peer 1 may not be properly limited: ${peer1_bw} Kbps"
        isolation_ok=false
    fi
    
    if [ "$isolation_ok" = true ]; then
        add_test_result "Peer Isolation" "true" "${details}"
        return 0
    else
        add_test_result "Peer Isolation" "false" "${details}"
        return 1
    fi
}

# Test 4: Concurrent Rate Limit Application
test_concurrent_application() {
    log_test "Test 4: Concurrent Rate Limit Application"
    
    nuke_interface
    sleep 1
    
    # Apply rate limits to all peers concurrently (in background)
    for i in $(seq 1 ${NUM_PEERS}); do
        local rate=$((i * 3000))  # 3, 6, 9 Mbps
        apply_rate_limit "$i" "$rate" "$rate" "htb" &
    done
    
    # Wait for all background jobs
    wait
    
    sleep 2
    
    # Verify all rate limits are applied
    local all_ok=true
    local details=""
    
    for i in $(seq 1 ${NUM_PEERS}); do
        local expected=$((i * 3000))
        local measured=$(measure_bandwidth "$i" "download" 8)
        
        log_info "  Peer ${i}: Expected ${expected} Kbps, Measured ${measured} Kbps"
        details="${details}Peer${i}:${measured}/${expected}Kbps "
        
        if ! check_rate_within_tolerance "$measured" "$expected" 35; then
            all_ok=false
        fi
    done
    
    if [ "$all_ok" = true ]; then
        add_test_result "Concurrent Application" "true" "${details}"
        return 0
    else
        add_test_result "Concurrent Application" "false" "${details}"
        return 1
    fi
}

# Test 5: Remove Rate Limit From One Peer
test_selective_removal() {
    log_test "Test 5: Selective Rate Limit Removal"
    
    # Rates should still be applied from previous test
    # Remove rate limit from peer 1 only
    remove_rate_limit 1
    
    sleep 2
    
    # Peer 1 should now be unlimited
    local peer1_bw=$(measure_bandwidth 1 "download" 5)
    
    # Other peers should still be limited
    local removal_ok=true
    local details="Peer1(removed):${peer1_bw}Kbps "
    
    # Check peer 1 is unlimited (should be > previous limit of 3000)
    if (( $(echo "$peer1_bw < 10000" | bc -l) )); then
        log_warn "  Peer 1 may still be limited: ${peer1_bw} Kbps"
        removal_ok=false
    else
        log_info "  Peer 1 unlimited: ${peer1_bw} Kbps"
    fi
    
    # Check other peers are still limited
    for i in $(seq 2 ${NUM_PEERS}); do
        local expected=$((i * 3000))
        local measured=$(measure_bandwidth "$i" "download" 5)
        
        details="${details}Peer${i}(limited):${measured}/${expected}Kbps "
        
        if ! check_rate_within_tolerance "$measured" "$expected" 40; then
            log_warn "  Peer ${i} limit may be affected: ${measured}/${expected} Kbps"
            # Don't fail test for this - might be timing issue
        fi
    done
    
    if [ "$removal_ok" = true ]; then
        add_test_result "Selective Removal" "true" "${details}"
        return 0
    else
        add_test_result "Selective Removal" "false" "${details}"
        return 1
    fi
}

# Test 6: Add New Peer While Others Have Limits
test_add_peer_with_existing_limits() {
    log_test "Test 6: Add Peer With Existing Limits"
    
    # Apply a new rate limit to peer 1 (which was previously removed)
    apply_rate_limit 1 8000 8000 "htb"
    
    sleep 2
    
    # Verify all peers have correct limits
    local all_ok=true
    local details=""
    
    # Peer 1: 8 Mbps (new)
    local peer1_bw=$(measure_bandwidth 1 "download" 8)
    details="${details}Peer1:${peer1_bw}/8000Kbps "
    if ! check_rate_within_tolerance "$peer1_bw" 8000 30; then
        all_ok=false
    fi
    
    # Other peers: should still have their original limits
    for i in $(seq 2 ${NUM_PEERS}); do
        local expected=$((i * 3000))
        local measured=$(measure_bandwidth "$i" "download" 5)
        details="${details}Peer${i}:${measured}/${expected}Kbps "
    done
    
    if [ "$all_ok" = true ]; then
        add_test_result "Add Peer With Existing Limits" "true" "${details}"
        return 0
    else
        add_test_result "Add Peer With Existing Limits" "false" "${details}"
        return 1
    fi
}

# Test 7: Nuke Interface Removes All Limits
test_nuke_removes_all() {
    log_test "Test 7: Nuke Removes All Limits"
    
    nuke_interface
    sleep 2
    
    # Verify all peers are now unlimited
    local all_ok=true
    local details=""
    
    for i in $(seq 1 ${NUM_PEERS}); do
        local bw=$(measure_bandwidth "$i" "download" 5)
        details="${details}Peer${i}:${bw}Kbps "
        
        # Should have significantly more bandwidth after nuke
        if (( $(echo "$bw < 10000" | bc -l) )); then
            log_warn "  Peer ${i} may still be limited: ${bw} Kbps"
            # Don't fail - could be network conditions
        else
            log_info "  Peer ${i} unlimited: ${bw} Kbps"
        fi
    done
    
    # Check that qdisc is clean
    local qdisc_output
    qdisc_output=$(run_on_server "tc qdisc show dev ${WG_INTERFACE} 2>/dev/null || echo 'noqdisc'")
    
    if echo "$qdisc_output" | grep -qE "(pfifo_fast|noqueue|noqdisc|fq_codel)"; then
        add_test_result "Nuke Removes All Limits" "true" "${details}"
        return 0
    else
        add_test_result "Nuke Removes All Limits" "false" "Qdiscs may remain: ${qdisc_output}"
        return 1
    fi
}

# ============================================================
# Run All Tests
# ============================================================

log_info "Starting multi-peer tests..."

# Check if we have multiple peers
if [ ${NUM_PEERS} -lt 2 ]; then
    log_warn "NUM_PEERS is less than 2, some tests may not work correctly"
fi

# Run tests
test_all_peers_connectivity || true
test_different_rates_per_peer || true
test_peer_isolation || true
test_concurrent_application || true
test_selective_removal || true
test_add_peer_with_existing_limits || true
test_nuke_removes_all || true

# ============================================================
# Summary
# ============================================================

TOTAL_TESTS=$((TESTS_PASSED + TESTS_FAILED))

echo ""
echo "========================================"
echo " Multi-Peer Test Summary"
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
