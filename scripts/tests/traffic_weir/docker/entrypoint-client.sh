#!/bin/bash
# traffic-weir - Client Entrypoint Script
# Orchestrates WireGuard client setup

set -e

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
CYAN='\033[0;36m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[ENTRYPOINT]${NC} $1"; }
log_warn() { echo -e "${YELLOW}[ENTRYPOINT]${NC} $1"; }
log_error() { echo -e "${RED}[ENTRYPOINT]${NC} $1"; }
log_step() { echo -e "${CYAN}[ENTRYPOINT]${NC} $1"; }

echo ""
echo "========================================"
echo " Traffic-Weir Client Container"
echo "========================================"
echo ""

# Configuration from environment
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_SERVER_ENDPOINT="${WG_SERVER_ENDPOINT:-server:51820}"
WG_CLIENT_IP="${WG_CLIENT_IP:-10.0.0.2}"
CLIENT_ID="${CLIENT_ID:-1}"
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"

log_info "Configuration:"
log_info "  Client ID:        ${CLIENT_ID}"
log_info "  WG Interface:     ${WG_INTERFACE}"
log_info "  Client IP:        ${WG_CLIENT_IP}"
log_info "  Server IP:        ${WG_SERVER_IP}"
log_info "  Server Endpoint:  ${WG_SERVER_ENDPOINT}"
echo ""

# Check for required capabilities
log_step "Checking capabilities..."

if ! ip link add dummy0 type dummy 2>/dev/null; then
    log_error "NET_ADMIN capability not available"
    log_error "Container must be run with --cap-add=NET_ADMIN"
    exit 1
fi
ip link del dummy0 2>/dev/null || true
log_info "NET_ADMIN capability available"

# Check for WireGuard module
if ! modprobe wireguard 2>/dev/null; then
    log_warn "WireGuard kernel module not loaded (may work with userspace implementation)"
fi

# Create required directories
mkdir -p "${WG_KEYS_DIR}"
mkdir -p /etc/wireguard
mkdir -p /results
mkdir -p /logs

# Wait for server to be reachable
log_step "Waiting for server to be reachable..."
SERVER_HOST=$(echo "${WG_SERVER_ENDPOINT}" | cut -d':' -f1)
SERVER_PORT=$(echo "${WG_SERVER_ENDPOINT}" | cut -d':' -f2)

TIMEOUT=120
ELAPSED=0
while ! nc -z -u "${SERVER_HOST}" "${SERVER_PORT}" 2>/dev/null; do
    # Also try TCP check for DNS/network reachability
    if getent hosts "${SERVER_HOST}" > /dev/null 2>&1; then
        # Host is resolvable, assume server is ready
        break
    fi
    
    if [ $ELAPSED -ge $TIMEOUT ]; then
        log_warn "Timeout waiting for server, proceeding anyway..."
        break
    fi
    sleep 1
    ELAPSED=$((ELAPSED + 1))
    if [ $((ELAPSED % 10)) -eq 0 ]; then
        log_info "Still waiting for server... (${ELAPSED}s)"
    fi
done

log_info "Server appears reachable"

echo ""
log_step "Starting WireGuard client setup..."

# Export variables for WireGuard setup script
export WG_INTERFACE
export WG_SERVER_IP
export WG_SERVER_ENDPOINT
export WG_CLIENT_IP
export CLIENT_ID
export WG_KEYS_DIR

# Run WireGuard setup in background (it keeps running)
/wg-setup-client.sh &
WG_SETUP_PID=$!

# Wait for WireGuard to be ready
log_info "Waiting for WireGuard to be ready..."
TIMEOUT=120
ELAPSED=0
while ! wg show "${WG_INTERFACE}" > /dev/null 2>&1; do
    if [ $ELAPSED -ge $TIMEOUT ]; then
        log_error "Timeout waiting for WireGuard interface"
        exit 1
    fi
    sleep 1
    ELAPSED=$((ELAPSED + 1))
    if [ $((ELAPSED % 10)) -eq 0 ]; then
        log_info "Still waiting for WireGuard... (${ELAPSED}s)"
    fi
done

log_info "WireGuard interface ${WG_INTERFACE} is up"

# Show WireGuard status
echo ""
log_step "WireGuard Status:"
wg show "${WG_INTERFACE}"

# Wait for tunnel to establish
log_step "Waiting for tunnel to establish..."
sleep 3

# Test connectivity
log_step "Testing connectivity to server..."
PING_SUCCESS=false
for i in 1 2 3 4 5; do
    if ping -c 1 -W 2 ${WG_SERVER_IP} > /dev/null 2>&1; then
        PING_SUCCESS=true
        log_info "Connectivity test successful!"
        break
    fi
    log_info "Ping attempt $i failed, retrying..."
    sleep 2
done

if [ "$PING_SUCCESS" = false ]; then
    log_warn "Could not ping server via WireGuard tunnel"
    log_warn "This may be normal if the tunnel is still establishing"
fi

echo ""
log_info "========================================"
log_info " Client Ready"
log_info "========================================"
log_info "Client ID:         ${CLIENT_ID}"
log_info "Client IP:         ${WG_CLIENT_IP}"
log_info "Server IP:         ${WG_SERVER_IP}"
log_info "Interface:         ${WG_INTERFACE}"
log_info "Connectivity:      ${PING_SUCCESS}"
log_info "========================================"
echo ""

# Keep container running by waiting for WireGuard setup script
wait $WG_SETUP_PID
