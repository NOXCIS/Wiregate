#!/bin/bash
# Comprehensive Bandwidth Test Suite for traffic-weir
# Tests rate limiting accuracy across different scenarios and schedulers

set -e

# Configuration
SERVER_CONTAINER="${SERVER_CONTAINER:-traffic-weir-bw-server}"
WG_INTERFACE="${WG_INTERFACE:-wg0}"
AWG_INTERFACE="${AWG_INTERFACE:-awg0}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
AWG_SERVER_IP="${AWG_SERVER_IP:-10.1.0.1}"
RESULTS_DIR="${RESULTS_DIR:-/results}"
IPERF_DURATION="${IPERF_DURATION:-10}"
TEST_TOLERANCE="${TEST_TOLERANCE:-25}"
PROTOCOLS="${PROTOCOLS:-wg}"

# Colors
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
CYAN='\033[0;36m'
BLUE='\033[0;34m'
MAGENTA='\033[0;35m'
NC='\033[0m'

log_info()    { echo -e "${GREEN}[INFO]${NC} $1"; }
log_warn()    { echo -e "${YELLOW}[WARN]${NC} $1"; }
log_error()   { echo -e "${RED}[ERROR]${NC} $1"; }
log_test()    { echo -e "${CYAN}[TEST]${NC} $1"; }
log_section() { echo -e "${MAGENTA}[====]${NC} $1"; }
log_result()  { echo -e "${BLUE}[RESULT]${NC} $1"; }

# Create results directory
mkdir -p "${RESULTS_DIR}"

TIMESTAMP=$(date +%Y%m%d_%H%M%S)
REPORT_FILE="${RESULTS_DIR}/bandwidth_test_report_${TIMESTAMP}.md"
JSON_FILE="${RESULTS_DIR}/bandwidth_test_results_${TIMESTAMP}.json"

# Initialize results
TOTAL_TESTS=0
PASSED_TESTS=0
FAILED_TESTS=0
TEST_RESULTS='{"tests": [], "summary": {}, "config": {}}'

echo ""
echo "########################################################"
echo "#                                                      #"
echo "#   Traffic-Weir Bandwidth Test Suite                  #"
echo "#                                                      #"
echo "########################################################"
echo ""
echo "Server Container: ${SERVER_CONTAINER}"
echo "Protocols:        ${PROTOCOLS}"
echo "Test Tolerance:   ${TEST_TOLERANCE}%"
echo "iperf Duration:   ${IPERF_DURATION}s"
echo "Results:          ${REPORT_FILE}"
echo ""

# Initialize markdown report
cat > "${REPORT_FILE}" << EOF
# Traffic-Weir Bandwidth Test Report

**Date:** $(date -Iseconds)
**Server:** ${SERVER_CONTAINER}
**Protocols:** ${PROTOCOLS}
**Test Tolerance:** ${TEST_TOLERANCE}%

---

## Test Results

EOF

# Helper functions
run_on_server() {
    docker exec "${SERVER_CONTAINER}" bash -c "$@"
}

run_on_client() {
    local client="$1"
    shift
    docker exec "${client}" bash -c "$@"
}

get_peer_key() {
    local interface="$1"
    local peer_num="${2:-1}"
    local peer_info_file="/wg-keys/${interface}-peer${peer_num}.info"
    
    run_on_server "cat ${peer_info_file} 2>/dev/null | cut -d':' -f1" || \
    run_on_server "wg show ${interface} peers 2>/dev/null | head -1" || \
    run_on_server "awg show ${interface} peers 2>/dev/null | head -1" || \
    echo ""
}

get_peer_ip() {
    local interface="$1"
    local peer_num="${2:-1}"
    local peer_info_file="/wg-keys/${interface}-peer${peer_num}.info"
    
    run_on_server "cat ${peer_info_file} 2>/dev/null | cut -d':' -f2" || echo ""
}

apply_rate_limit() {
    local interface="$1"
    local peer_key="$2"
    local peer_ip="$3"
    local upload_rate="$4"
    local download_rate="$5"
    local scheduler="${6:-htb}"
    local protocol="${7:-wg}"
    
    log_info "Applying rate limit: up=${upload_rate}Kbps, down=${download_rate}Kbps, scheduler=${scheduler}"
    
    run_on_server "traffic-weir -interface ${interface} -peer '${peer_key}' \
        -upload-rate ${upload_rate} -download-rate ${download_rate} \
        -scheduler ${scheduler} -protocol ${protocol} -allowed-ips ${peer_ip}" || true
}

remove_rate_limit() {
    local interface="$1"
    local peer_key="$2"
    local peer_ip="$3"
    local protocol="${4:-wg}"
    
    log_info "Removing rate limit for peer..."
    
    run_on_server "traffic-weir -interface ${interface} -peer '${peer_key}' \
        -remove -protocol ${protocol} -allowed-ips ${peer_ip}" || true
}

nuke_interface() {
    local interface="$1"
    log_info "Nuking interface ${interface}..."
    run_on_server "traffic-weir -interface ${interface} -nuke" || true
}

measure_bandwidth() {
    local client="$1"
    local server_ip="$2"
    local direction="$3"
    local duration="${4:-${IPERF_DURATION}}"
    
    local iperf_args="-c ${server_ip} -t ${duration} -J"
    if [ "$direction" = "download" ]; then
        iperf_args="${iperf_args} -R"
    fi
    
    local result
    result=$(run_on_client "$client" "iperf3 ${iperf_args} 2>/dev/null" || echo '{"error": "iperf failed"}')
    
    local bps
    if [ "$direction" = "download" ]; then
        bps=$(echo "$result" | jq -r '.end.sum_received.bits_per_second // 0' 2>/dev/null)
    else
        bps=$(echo "$result" | jq -r '.end.sum_sent.bits_per_second // 0' 2>/dev/null)
    fi
    
    if [ -z "$bps" ] || [ "$bps" = "null" ]; then
        bps=0
    fi
    
    # Convert to Kbps
    echo "scale=2; $bps / 1000" | bc
}

check_rate_within_tolerance() {
    local measured="$1"
    local expected="$2"
    local tolerance="${3:-${TEST_TOLERANCE}}"
    
    local lower=$(echo "scale=2; $expected * (1 - $tolerance / 100)" | bc)
    local upper=$(echo "scale=2; $expected * (1 + $tolerance / 100)" | bc)
    
    if (( $(echo "$measured >= $lower && $measured <= $upper" | bc -l) )); then
        return 0
    else
        return 1
    fi
}

add_test_result() {
    local test_name="$1"
    local passed="$2"
    local expected="$3"
    local measured="$4"
    local details="$5"
    
    TOTAL_TESTS=$((TOTAL_TESTS + 1))
    
    if [ "$passed" = "true" ]; then
        PASSED_TESTS=$((PASSED_TESTS + 1))
        log_result "PASS: ${test_name}"
    else
        FAILED_TESTS=$((FAILED_TESTS + 1))
        log_result "FAIL: ${test_name}"
    fi
    
    # Add to markdown report
    local status_icon
    if [ "$passed" = "true" ]; then
        status_icon="✅"
    else
        status_icon="❌"
    fi
    
    cat >> "${REPORT_FILE}" << EOF
### ${status_icon} ${test_name}

- **Expected:** ${expected} Kbps
- **Measured:** ${measured} Kbps
- **Details:** ${details}

EOF
    
    # Add to JSON results
    TEST_RESULTS=$(echo "$TEST_RESULTS" | jq \
        --arg name "$test_name" \
        --arg passed "$passed" \
        --arg expected "$expected" \
        --arg measured "$measured" \
        --arg details "$details" \
        '.tests += [{
            "name": $name,
            "passed": ($passed == "true"),
            "expected_kbps": ($expected | tonumber),
            "measured_kbps": ($measured | tonumber),
            "details": $details
        }]')
}

# ============================================================
# Test Suites
# ============================================================

run_baseline_test() {
    local interface="$1"
    local server_ip="$2"
    local client="$3"
    local protocol="$4"
    
    log_section "Baseline Bandwidth Test (${protocol})"
    
    # Ensure no rate limits
    nuke_interface "$interface"
    sleep 2
    
    log_test "Measuring upload bandwidth..."
    local upload_bw=$(measure_bandwidth "$client" "$server_ip" "upload" 5)
    
    log_test "Measuring download bandwidth..."
    local download_bw=$(measure_bandwidth "$client" "$server_ip" "download" 5)
    
    log_info "Baseline ${protocol} - Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
    
    # Store baseline
    eval "BASELINE_${protocol}_UPLOAD=${upload_bw}"
    eval "BASELINE_${protocol}_DOWNLOAD=${download_bw}"
    
    if (( $(echo "$upload_bw > 0 && $download_bw > 0" | bc -l) )); then
        add_test_result "Baseline (${protocol})" "true" "N/A" "${upload_bw}/${download_bw}" "Upload: ${upload_bw} Kbps, Download: ${download_bw} Kbps"
    else
        add_test_result "Baseline (${protocol})" "false" "N/A" "0" "Failed to measure baseline bandwidth"
    fi
}

run_rate_limit_test() {
    local interface="$1"
    local server_ip="$2"
    local client="$3"
    local protocol="$4"
    local scheduler="$5"
    local upload_limit="$6"
    local download_limit="$7"
    local peer_num="${8:-1}"
    
    local test_name="Rate Limit ${protocol}/${scheduler} (up:${upload_limit}K/down:${download_limit}K)"
    log_section "$test_name"
    
    local peer_key=$(get_peer_key "$interface" "$peer_num")
    local peer_ip=$(get_peer_ip "$interface" "$peer_num")
    
    if [ -z "$peer_key" ]; then
        log_error "Could not get peer key"
        add_test_result "$test_name" "false" "${upload_limit}/${download_limit}" "0" "Failed to get peer key"
        return
    fi
    
    # Apply rate limit
    nuke_interface "$interface"
    sleep 1
    apply_rate_limit "$interface" "$peer_key" "$peer_ip" "$upload_limit" "$download_limit" "$scheduler" "$protocol"
    sleep 2
    
    # Measure bandwidth
    local measured_upload=0
    local measured_download=0
    
    if [ "$upload_limit" -gt 0 ]; then
        log_test "Measuring upload bandwidth..."
        measured_upload=$(measure_bandwidth "$client" "$server_ip" "upload")
        log_info "Upload - Expected: ${upload_limit} Kbps, Measured: ${measured_upload} Kbps"
    fi
    
    if [ "$download_limit" -gt 0 ]; then
        log_test "Measuring download bandwidth..."
        measured_download=$(measure_bandwidth "$client" "$server_ip" "download")
        log_info "Download - Expected: ${download_limit} Kbps, Measured: ${measured_download} Kbps"
    fi
    
    # Validate
    local upload_ok=true
    local download_ok=true
    
    if [ "$upload_limit" -gt 0 ]; then
        if ! check_rate_within_tolerance "$measured_upload" "$upload_limit"; then
            upload_ok=false
        fi
    fi
    
    if [ "$download_limit" -gt 0 ]; then
        if ! check_rate_within_tolerance "$measured_download" "$download_limit"; then
            download_ok=false
        fi
    fi
    
    local passed="true"
    if [ "$upload_ok" = false ] || [ "$download_ok" = false ]; then
        passed="false"
    fi
    
    add_test_result "$test_name" "$passed" "${upload_limit}/${download_limit}" "${measured_upload}/${measured_download}" \
        "Upload: ${measured_upload}/${upload_limit} Kbps (ok=${upload_ok}), Download: ${measured_download}/${download_limit} Kbps (ok=${download_ok})"
    
    # Cleanup
    nuke_interface "$interface"
}

run_scheduler_comparison() {
    local interface="$1"
    local server_ip="$2"
    local client="$3"
    local protocol="$4"
    
    log_section "Scheduler Comparison (${protocol})"
    
    local schedulers=("htb" "hfsc" "cake")
    local test_rate=5000  # 5 Mbps
    
    for scheduler in "${schedulers[@]}"; do
        run_rate_limit_test "$interface" "$server_ip" "$client" "$protocol" "$scheduler" "$test_rate" "$test_rate"
    done
}

run_multi_rate_test() {
    local interface="$1"
    local server_ip="$2"
    local client="$3"
    local protocol="$4"
    
    log_section "Multi-Rate Tests (${protocol})"
    
    local rates=("1000" "2000" "5000" "10000" "20000")
    
    for rate in "${rates[@]}"; do
        run_rate_limit_test "$interface" "$server_ip" "$client" "$protocol" "htb" "$rate" "$rate"
    done
}

run_asymmetric_rate_test() {
    local interface="$1"
    local server_ip="$2"
    local client="$3"
    local protocol="$4"
    
    log_section "Asymmetric Rate Tests (${protocol})"
    
    # Common asymmetric scenarios
    run_rate_limit_test "$interface" "$server_ip" "$client" "$protocol" "htb" "1000" "10000"  # 1M up, 10M down
    run_rate_limit_test "$interface" "$server_ip" "$client" "$protocol" "htb" "5000" "20000"  # 5M up, 20M down
    run_rate_limit_test "$interface" "$server_ip" "$client" "$protocol" "htb" "10000" "2000"  # 10M up, 2M down (reverse asymmetric)
}

# ============================================================
# Main Test Execution
# ============================================================

log_info "Waiting for containers to be ready..."
sleep 10

# WireGuard tests
if [[ "$PROTOCOLS" == *"wg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    log_section "======== WireGuard Tests ========"
    
    # Find first WG client
    WG_CLIENT="traffic-weir-client-wg-1"
    
    # Baseline
    run_baseline_test "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg"
    
    # Rate limit tests
    run_rate_limit_test "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg" "htb" 5000 5000
    run_rate_limit_test "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg" "htb" 10000 10000
    run_rate_limit_test "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg" "htb" 1000 1000
    
    # Scheduler comparison
    run_scheduler_comparison "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg"
    
    # Asymmetric tests
    run_asymmetric_rate_test "$WG_INTERFACE" "$WG_SERVER_IP" "$WG_CLIENT" "wg"
fi

# AmneziaWG tests
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    log_section "======== AmneziaWG Tests ========"
    
    # Find first AWG client
    AWG_CLIENT="traffic-weir-client-awg-1"
    
    # Baseline
    run_baseline_test "$AWG_INTERFACE" "$AWG_SERVER_IP" "$AWG_CLIENT" "awg"
    
    # Rate limit tests
    run_rate_limit_test "$AWG_INTERFACE" "$AWG_SERVER_IP" "$AWG_CLIENT" "awg" "htb" 5000 5000
    run_rate_limit_test "$AWG_INTERFACE" "$AWG_SERVER_IP" "$AWG_CLIENT" "awg" "htb" 10000 10000
    
    # Scheduler comparison
    run_scheduler_comparison "$AWG_INTERFACE" "$AWG_SERVER_IP" "$AWG_CLIENT" "awg"
fi

# ============================================================
# Generate Summary
# ============================================================

echo ""
log_section "======== Test Summary ========"
echo ""
echo "Total Tests:  ${TOTAL_TESTS}"
echo "Passed:       ${PASSED_TESTS}"
echo "Failed:       ${FAILED_TESTS}"
echo ""

PASS_RATE=0
if [ $TOTAL_TESTS -gt 0 ]; then
    PASS_RATE=$(echo "scale=1; $PASSED_TESTS * 100 / $TOTAL_TESTS" | bc)
fi

if [ $FAILED_TESTS -eq 0 ]; then
    log_info "All tests passed! (${PASS_RATE}%)"
else
    log_warn "${FAILED_TESTS} tests failed (${PASS_RATE}% pass rate)"
fi

# Add summary to markdown report
cat >> "${REPORT_FILE}" << EOF
---

## Summary

| Metric | Value |
|--------|-------|
| Total Tests | ${TOTAL_TESTS} |
| Passed | ${PASSED_TESTS} |
| Failed | ${FAILED_TESTS} |
| Pass Rate | ${PASS_RATE}% |

**Generated:** $(date -Iseconds)
EOF

# Update JSON results
TEST_RESULTS=$(echo "$TEST_RESULTS" | jq \
    --arg total "$TOTAL_TESTS" \
    --arg passed "$PASSED_TESTS" \
    --arg failed "$FAILED_TESTS" \
    --arg rate "$PASS_RATE" \
    --arg timestamp "$(date -Iseconds)" \
    --arg protocols "$PROTOCOLS" \
    --arg tolerance "$TEST_TOLERANCE" \
    '.summary = {
        "total": ($total | tonumber),
        "passed": ($passed | tonumber),
        "failed": ($failed | tonumber),
        "pass_rate": ($rate | tonumber),
        "timestamp": $timestamp
    } | .config = {
        "protocols": $protocols,
        "tolerance_percent": ($tolerance | tonumber),
        "iperf_duration_seconds": '"${IPERF_DURATION}"'
    }')

# Save JSON results
echo "$TEST_RESULTS" > "${JSON_FILE}"

log_info "Report saved to: ${REPORT_FILE}"
log_info "JSON results saved to: ${JSON_FILE}"

# Exit with appropriate code
if [ $FAILED_TESTS -gt 0 ]; then
    exit 1
fi

exit 0
