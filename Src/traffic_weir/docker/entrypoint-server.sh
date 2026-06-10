#!/bin/bash
# traffic-weir - Server Entrypoint Script
# Orchestrates WireGuard server setup and starts traffic-weir monitoring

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
echo " Traffic-Weir Server Container"
echo "========================================"
echo ""

# Configuration from environment
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_LISTEN_PORT="${WG_LISTEN_PORT:-51820}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
NUM_PEERS="${NUM_PEERS:-1}"

log_info "Configuration:"
log_info "  WG Interface: ${WG_INTERFACE}"
log_info "  Listen Port:  ${WG_LISTEN_PORT}"
log_info "  Server IP:    ${WG_SERVER_IP}"
log_info "  Num Peers:    ${NUM_PEERS}"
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

# Check traffic-weir is available
if ! command -v traffic-weir &> /dev/null; then
    log_error "traffic-weir binary not found"
    exit 1
fi
log_info "traffic-weir binary available"

# Check tc is available
if ! command -v tc &> /dev/null; then
    log_error "tc (traffic control) not found"
    exit 1
fi
log_info "tc (traffic control) available"

# Create required directories
mkdir -p "${WG_KEYS_DIR}"
mkdir -p /etc/wireguard
mkdir -p /results
mkdir -p /logs

echo ""
log_step "Starting WireGuard server setup..."

# Export variables for WireGuard setup script
export WG_INTERFACE
export WG_LISTEN_PORT
export WG_SERVER_IP
export WG_KEYS_DIR
export NUM_PEERS

# Run WireGuard setup in background (it keeps running)
/wg-setup-server.sh &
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

# Verify traffic-weir works
echo ""
log_step "Testing traffic-weir..."
if traffic-weir -interface ${WG_INTERFACE} -nuke 2>/dev/null; then
    log_info "traffic-weir nuke test successful"
else
    log_warn "traffic-weir nuke test had warnings (may be normal)"
fi

# Show initial tc state
echo ""
log_step "Initial Traffic Control State:"
tc qdisc show dev ${WG_INTERFACE} 2>/dev/null || log_info "No qdiscs configured yet"

echo ""
log_info "========================================"
log_info " Server Ready"
log_info "========================================"
log_info "Server IP:         ${WG_SERVER_IP}"
log_info "WireGuard Port:    ${WG_LISTEN_PORT}/udp"
log_info "Interface:         ${WG_INTERFACE}"
log_info "traffic-weir:      Ready"
log_info "========================================"
echo ""

# Keep container running by waiting for WireGuard setup script
wait $WG_SETUP_PID
