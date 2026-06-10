#!/bin/bash
# Traffic-Weir Server Entrypoint
# Supports both WireGuard and AmneziaWG interfaces for rate limiting tests

set -e

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
CYAN='\033[0;36m'
BLUE='\033[0;34m'
NC='\033[0m'

log_info()  { echo -e "${GREEN}[SERVER]${NC} $1"; }
log_warn()  { echo -e "${YELLOW}[SERVER]${NC} $1"; }
log_error() { echo -e "${RED}[SERVER]${NC} $1"; }
log_step()  { echo -e "${CYAN}[SERVER]${NC} $1"; }
log_debug() { echo -e "${BLUE}[SERVER]${NC} $1"; }

echo ""
echo "========================================"
echo " Traffic-Weir Bandwidth Test Server"
echo "========================================"
echo ""

# Configuration from environment
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
RESULTS_DIR="${RESULTS_DIR:-/results}"
LOGS_DIR="${LOGS_DIR:-/logs}"
PROTOCOLS="${PROTOCOLS:-wg}"  # wg, awg, or both

# Interface configurations
# WireGuard
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_LISTEN_PORT="${WG_LISTEN_PORT:-51820}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_NUM_PEERS="${WG_NUM_PEERS:-3}"

# AmneziaWG
AWG_INTERFACE="${AWG_INTERFACE:-awg0}"
AWG_LISTEN_PORT="${AWG_LISTEN_PORT:-51830}"
AWG_SERVER_IP="${AWG_SERVER_IP:-10.1.0.1}"
AWG_NUM_PEERS="${AWG_NUM_PEERS:-3}"

log_info "Configuration:"
log_info "  Protocols:        ${PROTOCOLS}"
log_info "  WG Interface:     ${WG_INTERFACE}"
log_info "  WG Listen Port:   ${WG_LISTEN_PORT}"
log_info "  WG Server IP:     ${WG_SERVER_IP}"
log_info "  WG Num Peers:     ${WG_NUM_PEERS}"
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    log_info "  AWG Interface:    ${AWG_INTERFACE}"
    log_info "  AWG Listen Port:  ${AWG_LISTEN_PORT}"
    log_info "  AWG Server IP:    ${AWG_SERVER_IP}"
    log_info "  AWG Num Peers:    ${AWG_NUM_PEERS}"
fi
echo ""

# Create required directories
mkdir -p "${WG_KEYS_DIR}" "${RESULTS_DIR}" "${LOGS_DIR}" /etc/wireguard

# Check capabilities
log_step "Checking capabilities..."
if ! ip link add dummy0 type dummy 2>/dev/null; then
    log_error "NET_ADMIN capability not available"
    exit 1
fi
ip link del dummy0 2>/dev/null || true
log_info "NET_ADMIN capability available"

# Check tools
for tool in wg tc iperf3; do
    if ! command -v $tool &> /dev/null; then
        log_error "$tool not found"
        exit 1
    fi
done
log_info "Required tools available"

# Check traffic-weir
if ! command -v traffic-weir &> /dev/null; then
    log_error "traffic-weir binary not found"
    exit 1
fi
log_info "traffic-weir available"

# Check AmneziaWG if needed
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    if ! command -v awg &> /dev/null; then
        log_warn "AmneziaWG (awg) not found, AWG tests will be skipped"
        PROTOCOLS="wg"
    else
        log_info "AmneziaWG available"
        # Generate AWG parameters
        /scripts/common/generate-awg-params.sh "${WG_KEYS_DIR}/awg-params.env"
    fi
fi

# Setup interface - Start WG first, then add peers dynamically
setup_interface() {
    local protocol=$1
    local interface=$2
    local listen_port=$3
    local server_ip=$4
    local num_peers=$5
    
    log_step "Setting up ${protocol} interface: ${interface}"
    
    # Generate keys
    local key_prefix="${WG_KEYS_DIR}/${interface}"
    /scripts/common/generate-keys.sh "$key_prefix" "$protocol"
    
    local private_key=$(cat "${key_prefix}.key")
    local public_key=$(cat "${key_prefix}.pub")
    
    # Store public key for clients
    cp "${key_prefix}.pub" "${WG_KEYS_DIR}/${interface}-server.pub"
    
    # Generate configuration (without peers initially)
    /scripts/common/generate-config.sh server "$interface" "$protocol" \
        "$listen_port" "$server_ip" "$private_key"
    
    log_info "${interface} server public key: ${public_key}"
    
    # Start interface FIRST (before waiting for clients)
    log_info "Starting ${interface}..."
    
    # Remove existing interface if present
    ip link del "${interface}" 2>/dev/null || true
    
    # Determine which commands to use
    local quick_cmd="wg-quick"
    local wg_cmd="wg"
    if [ "$protocol" = "awg" ]; then
        if command -v awg-quick &> /dev/null; then
            quick_cmd="awg-quick"
        fi
        if command -v awg &> /dev/null; then
            wg_cmd="awg"
        fi
    fi
    
    if $quick_cmd up "${interface}" 2>/dev/null; then
        log_info "${interface} started with ${quick_cmd}"
    else
        log_warn "${quick_cmd} failed, attempting manual setup..."
        
        ip link add dev "${interface}" type wireguard
        ip addr add "${server_ip}/24" dev "${interface}"
        
        # Apply configuration
        $wg_cmd setconf "${interface}" <(grep -v "^Address" "/etc/wireguard/${interface}.conf" | grep -v "^\[Interface\]" | sed '/^$/d')
        
        ip link set up dev "${interface}"
        log_info "${interface} started manually"
    fi
    
    # Signal that server is ready for clients
    touch "${WG_KEYS_DIR}/${interface}-server.ready"
    
    # Show status
    log_info "${interface} status:"
    $wg_cmd show "${interface}" 2>/dev/null || wg show "${interface}" 2>/dev/null || true
    
    # Now wait for client public keys and add them dynamically
    log_step "Waiting for client peers..."
    for i in $(seq 1 ${num_peers}); do
        local client_ip
        if [ "$protocol" = "wg" ]; then
            client_ip="10.0.0.$((i + 1))"
        else
            client_ip="10.1.0.$((i + 1))"
        fi
        
        local client_pub_file="${WG_KEYS_DIR}/${interface}-client${i}.pub"
        
        log_info "Waiting for client ${i} public key (${client_pub_file})..."
        
        local timeout=180
        local elapsed=0
        while [ ! -f "${client_pub_file}" ]; do
            if [ $elapsed -ge $timeout ]; then
                log_warn "Timeout waiting for client ${i} public key, continuing..."
                break
            fi
            sleep 1
            elapsed=$((elapsed + 1))
            if [ $((elapsed % 30)) -eq 0 ]; then
                log_info "  Still waiting for client ${i} key... (${elapsed}s)"
            fi
        done
        
        if [ -f "${client_pub_file}" ]; then
            local client_public_key=$(cat "${client_pub_file}")
            log_info "Client ${i} public key received: ${client_public_key:0:20}..."
            
            # Add peer dynamically using wg set
            $wg_cmd set "${interface}" peer "${client_public_key}" allowed-ips "${client_ip}/32"
            
            # Also add to config file for persistence
            cat >> "/etc/wireguard/${interface}.conf" << EOF

[Peer]
# Client ${i}
PublicKey = ${client_public_key}
AllowedIPs = ${client_ip}/32
EOF
            
            # Save peer info for traffic-weir
            echo "${client_public_key}:${client_ip}" > "${WG_KEYS_DIR}/${interface}-peer${i}.info"
            
            log_info "Added peer ${i} (${client_ip}) to ${interface}"
        fi
    done
    
    # Final status
    log_info "${interface} final status:"
    $wg_cmd show "${interface}" 2>/dev/null || wg show "${interface}" 2>/dev/null || true
}

# Setup WireGuard interface
if [[ "$PROTOCOLS" == *"wg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    setup_interface "wg" "$WG_INTERFACE" "$WG_LISTEN_PORT" "$WG_SERVER_IP" "$WG_NUM_PEERS"
fi

# Setup AmneziaWG interface
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    setup_interface "awg" "$AWG_INTERFACE" "$AWG_LISTEN_PORT" "$AWG_SERVER_IP" "$AWG_NUM_PEERS"
fi

# Start iperf3 servers
log_step "Starting iperf3 servers..."

if [[ "$PROTOCOLS" == *"wg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    iperf3 -s -D --bind "${WG_SERVER_IP}" -p 5201 2>/dev/null || log_warn "iperf3 WG server may already be running"
    log_info "iperf3 server started on ${WG_SERVER_IP}:5201"
fi

if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    iperf3 -s -D --bind "${AWG_SERVER_IP}" -p 5201 2>/dev/null || log_warn "iperf3 AWG server may already be running"
    log_info "iperf3 server started on ${AWG_SERVER_IP}:5201"
fi

# Test traffic-weir
log_step "Testing traffic-weir..."
if [[ "$PROTOCOLS" == *"wg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    traffic-weir -interface ${WG_INTERFACE} -nuke 2>/dev/null && log_info "traffic-weir WG test successful" || true
fi
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    traffic-weir -interface ${AWG_INTERFACE} -nuke 2>/dev/null && log_info "traffic-weir AWG test successful" || true
fi

echo ""
log_info "========================================"
log_info " Server Ready"
log_info "========================================"
if [[ "$PROTOCOLS" == *"wg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    log_info "WireGuard:   ${WG_SERVER_IP} (${WG_INTERFACE}:${WG_LISTEN_PORT})"
fi
if [[ "$PROTOCOLS" == *"awg"* ]] || [[ "$PROTOCOLS" == "both" ]]; then
    log_info "AmneziaWG:   ${AWG_SERVER_IP} (${AWG_INTERFACE}:${AWG_LISTEN_PORT})"
fi
log_info "traffic-weir: Ready"
log_info "iperf3:       Ready"
log_info "========================================"
echo ""

# Monitor loop
ITERATION=0
while true; do
    # Log status periodically
    if [ $((ITERATION % 12)) -eq 0 ]; then
        for iface in ${WG_INTERFACE} ${AWG_INTERFACE}; do
            if ip link show "${iface}" > /dev/null 2>&1; then
                log_debug "${iface} is up"
            fi
        done 2>/dev/null
    fi
    
    sleep 5
    ITERATION=$((ITERATION + 1))
done
