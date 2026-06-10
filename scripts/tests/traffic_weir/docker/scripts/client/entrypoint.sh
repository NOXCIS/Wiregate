#!/bin/bash
# Traffic-Weir Client Entrypoint
# Supports both WireGuard and AmneziaWG clients for rate limiting tests

set -e

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
CYAN='\033[0;36m'
BLUE='\033[0;34m'
NC='\033[0m'

log_info()  { echo -e "${GREEN}[CLIENT]${NC} $1"; }
log_warn()  { echo -e "${YELLOW}[CLIENT]${NC} $1"; }
log_error() { echo -e "${RED}[CLIENT]${NC} $1"; }
log_step()  { echo -e "${CYAN}[CLIENT]${NC} $1"; }
log_debug() { echo -e "${BLUE}[CLIENT]${NC} $1"; }

echo ""
echo "========================================"
echo " Traffic-Weir Bandwidth Test Client"
echo "========================================"
echo ""

# Configuration from environment
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
RESULTS_DIR="${RESULTS_DIR:-/results}"
CLIENT_ID="${CLIENT_ID:-1}"
PROTOCOL="${PROTOCOL:-wg}"  # wg or awg

# WireGuard config
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_SERVER_ENDPOINT="${WG_SERVER_ENDPOINT:-server:51820}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_CLIENT_IP="${WG_CLIENT_IP:-10.0.0.2}"

# AmneziaWG config
AWG_INTERFACE="${AWG_INTERFACE:-awg0}"
AWG_SERVER_ENDPOINT="${AWG_SERVER_ENDPOINT:-server:51830}"
AWG_SERVER_IP="${AWG_SERVER_IP:-10.1.0.1}"
AWG_CLIENT_IP="${AWG_CLIENT_IP:-10.1.0.2}"

log_info "Configuration:"
log_info "  Client ID:         ${CLIENT_ID}"
log_info "  Protocol:          ${PROTOCOL}"
if [ "$PROTOCOL" = "wg" ]; then
    log_info "  WG Interface:      ${WG_INTERFACE}"
    log_info "  WG Server Endpoint: ${WG_SERVER_ENDPOINT}"
    log_info "  WG Server IP:      ${WG_SERVER_IP}"
    log_info "  WG Client IP:      ${WG_CLIENT_IP}"
else
    log_info "  AWG Interface:     ${AWG_INTERFACE}"
    log_info "  AWG Server Endpoint: ${AWG_SERVER_ENDPOINT}"
    log_info "  AWG Server IP:     ${AWG_SERVER_IP}"
    log_info "  AWG Client IP:     ${AWG_CLIENT_IP}"
fi
echo ""

# Create required directories
mkdir -p "${WG_KEYS_DIR}" "${RESULTS_DIR}" /etc/wireguard

# Check capabilities
log_step "Checking capabilities..."
if ! ip link add dummy0 type dummy 2>/dev/null; then
    log_error "NET_ADMIN capability not available"
    exit 1
fi
ip link del dummy0 2>/dev/null || true
log_info "NET_ADMIN capability available"

# Check tools
for tool in wg iperf3; do
    if ! command -v $tool &> /dev/null; then
        log_error "$tool not found"
        exit 1
    fi
done
log_info "Required tools available"

# Check AmneziaWG if needed
if [ "$PROTOCOL" = "awg" ]; then
    if ! command -v awg &> /dev/null; then
        log_error "AmneziaWG (awg) not found"
        exit 1
    fi
    log_info "AmneziaWG available"
fi

# Determine interface and settings based on protocol
if [ "$PROTOCOL" = "wg" ]; then
    INTERFACE="$WG_INTERFACE"
    SERVER_ENDPOINT="$WG_SERVER_ENDPOINT"
    SERVER_IP="$WG_SERVER_IP"
    CLIENT_IP="$WG_CLIENT_IP"
    SERVER_IFACE="wg0"
else
    INTERFACE="$AWG_INTERFACE"
    SERVER_ENDPOINT="$AWG_SERVER_ENDPOINT"
    SERVER_IP="$AWG_SERVER_IP"
    CLIENT_IP="$AWG_CLIENT_IP"
    SERVER_IFACE="awg0"
fi

# Wait for server to be ready
log_step "Waiting for server configuration..."

SERVER_READY_FILE="${WG_KEYS_DIR}/${SERVER_IFACE}-server.ready"
SERVER_PUB_FILE="${WG_KEYS_DIR}/${SERVER_IFACE}-server.pub"

TIMEOUT=120
ELAPSED=0
while [ ! -f "${SERVER_READY_FILE}" ] || [ ! -f "${SERVER_PUB_FILE}" ]; do
    if [ $ELAPSED -ge $TIMEOUT ]; then
        log_error "Timeout waiting for server configuration"
        exit 1
    fi
    sleep 1
    ELAPSED=$((ELAPSED + 1))
    if [ $((ELAPSED % 15)) -eq 0 ]; then
        log_info "Still waiting for server... (${ELAPSED}s)"
    fi
done

log_info "Server configuration found"

# Load AWG params if needed
if [ "$PROTOCOL" = "awg" ] && [ -f "${WG_KEYS_DIR}/awg-params.env" ]; then
    source "${WG_KEYS_DIR}/awg-params.env"
fi

# Get server public key
SERVER_PUBKEY=$(cat "${SERVER_PUB_FILE}")
log_info "Server public key: ${SERVER_PUBKEY}"

# Generate client keys
log_step "Generating client keys..."
KEY_PREFIX="${WG_KEYS_DIR}/${SERVER_IFACE}-client${CLIENT_ID}"
/scripts/common/generate-keys.sh "$KEY_PREFIX" "$PROTOCOL"

PRIVATE_KEY=$(cat "${KEY_PREFIX}.key")
PUBLIC_KEY=$(cat "${KEY_PREFIX}.pub")

log_info "Client public key: ${PUBLIC_KEY}"

# Generate client configuration
log_step "Generating client configuration..."
/scripts/common/generate-config.sh client "$INTERFACE" "$PROTOCOL" \
    "$SERVER_ENDPOINT" "$CLIENT_IP" "$SERVER_IP" "$PRIVATE_KEY" "$SERVER_PUBKEY"

# Small delay to allow server to detect our public key
sleep 3

# Start interface
log_step "Starting ${INTERFACE}..."

# Remove existing interface if present
ip link del "${INTERFACE}" 2>/dev/null || true

# Determine which quick command to use
QUICK_CMD="wg-quick"
WG_CMD="wg"
if [ "$PROTOCOL" = "awg" ]; then
    if command -v awg-quick &> /dev/null; then
        QUICK_CMD="awg-quick"
    fi
    if command -v awg &> /dev/null; then
        WG_CMD="awg"
    fi
fi

if $QUICK_CMD up "${INTERFACE}" 2>/dev/null; then
    log_info "${INTERFACE} started with ${QUICK_CMD}"
else
    log_warn "${QUICK_CMD} failed, attempting manual setup..."
    
    ip link add dev "${INTERFACE}" type wireguard
    ip addr add "${CLIENT_IP}/24" dev "${INTERFACE}"
    
    # Apply configuration (strip Interface section)
    $WG_CMD setconf "${INTERFACE}" <(grep -v "^Address" "/etc/wireguard/${INTERFACE}.conf" | grep -v "^\[Interface\]" | grep -v "^MTU" | sed '/^$/d')
    
    ip link set up dev "${INTERFACE}"
    
    # Add default route through tunnel
    ip route add "${SERVER_IP}/32" dev "${INTERFACE}" 2>/dev/null || true
    
    log_info "${INTERFACE} started manually"
fi

# Show status
log_info "${INTERFACE} status:"
$WG_CMD show "${INTERFACE}" 2>/dev/null || wg show "${INTERFACE}" 2>/dev/null || true

# Wait for handshake
log_step "Waiting for handshake..."
sleep 3

# Test connectivity
log_step "Testing connectivity to server..."
PING_SUCCESS=false
for i in 1 2 3 4 5 6 7 8 9 10; do
    if ping -c 1 -W 2 ${SERVER_IP} > /dev/null 2>&1; then
        PING_SUCCESS=true
        log_info "Connectivity test successful!"
        break
    fi
    log_info "Ping attempt $i failed, retrying..."
    sleep 2
done

if [ "$PING_SUCCESS" = false ]; then
    log_warn "Could not ping server via tunnel"
    log_warn "This may be normal if the tunnel is still establishing"
fi

# Test iperf3 connectivity
log_step "Testing iperf3 server connectivity..."
IPERF_SUCCESS=false
for i in 1 2 3 4 5; do
    if iperf3 -c ${SERVER_IP} -t 1 -J > /dev/null 2>&1; then
        IPERF_SUCCESS=true
        log_info "iperf3 server reachable!"
        break
    fi
    log_info "iperf3 attempt $i failed, retrying..."
    sleep 2
done

if [ "$IPERF_SUCCESS" = false ]; then
    log_warn "Could not reach iperf3 server"
fi

echo ""
log_info "========================================"
log_info " Client Ready"
log_info "========================================"
log_info "Client ID:       ${CLIENT_ID}"
log_info "Protocol:        ${PROTOCOL}"
log_info "Interface:       ${INTERFACE}"
log_info "Client IP:       ${CLIENT_IP}"
log_info "Server IP:       ${SERVER_IP}"
log_info "Connectivity:    ${PING_SUCCESS}"
log_info "iperf3:          ${IPERF_SUCCESS}"
log_info "========================================"
echo ""

# Signal that client is ready
touch "${WG_KEYS_DIR}/${INTERFACE}-client${CLIENT_ID}.ready"

# Keep container running
while true; do
    # Periodic status check
    if ! ip link show "${INTERFACE}" > /dev/null 2>&1; then
        log_warn "${INTERFACE} went down, attempting restart..."
        $QUICK_CMD up "${INTERFACE}" 2>/dev/null || true
    fi
    sleep 30
done
