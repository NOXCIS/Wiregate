#!/bin/bash
# WireGuard Client Setup Script for traffic-weir testing
# Sets up WireGuard client interface to connect to server

set -e

# Configuration
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_SERVER_ENDPOINT="${WG_SERVER_ENDPOINT:-server:51820}"
WG_CLIENT_IP="${WG_CLIENT_IP:-10.0.0.2}"
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
WG_CONFIG_DIR="/etc/wireguard"
CLIENT_ID="${CLIENT_ID:-1}"
# Server key file prefix (default: server, can be wg1-server for multi-interface)
SERVER_KEY_FILE="${SERVER_KEY_FILE:-server}"

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[WG-CLIENT-${CLIENT_ID}]${NC} $1"; }
log_warn() { echo -e "${YELLOW}[WG-CLIENT-${CLIENT_ID}]${NC} $1"; }
log_error() { echo -e "${RED}[WG-CLIENT-${CLIENT_ID}]${NC} $1"; }

# Ensure required directories exist
mkdir -p "${WG_KEYS_DIR}"
mkdir -p "${WG_CONFIG_DIR}"

log_info "Starting WireGuard client setup..."
log_info "  Client ID: ${CLIENT_ID}"
log_info "  Interface: ${WG_INTERFACE}"
log_info "  Client IP: ${WG_CLIENT_IP}"
log_info "  Server Endpoint: ${WG_SERVER_ENDPOINT}"

# Determine client key prefix based on interface (wg0 uses 'client', others use 'interface-client')
if [ "${WG_INTERFACE}" = "wg0" ]; then
    CLIENT_KEY_PREFIX="client"
else
    CLIENT_KEY_PREFIX="${WG_INTERFACE}-client"
fi

# Generate client keys if they don't exist
CLIENT_KEY_FILE="${WG_KEYS_DIR}/${CLIENT_KEY_PREFIX}${CLIENT_ID}.key"
CLIENT_PUB_FILE="${WG_KEYS_DIR}/${CLIENT_KEY_PREFIX}${CLIENT_ID}.pub"

if [ ! -f "${CLIENT_KEY_FILE}" ]; then
    log_info "Generating client keys (${CLIENT_KEY_PREFIX}${CLIENT_ID})..."
    wg genkey > "${CLIENT_KEY_FILE}"
    wg pubkey < "${CLIENT_KEY_FILE}" > "${CLIENT_PUB_FILE}"
    chmod 600 "${CLIENT_KEY_FILE}"
    log_info "Client public key: $(cat ${CLIENT_PUB_FILE})"
else
    log_info "Using existing client keys"
    log_info "Client public key: $(cat ${CLIENT_PUB_FILE})"
fi

CLIENT_PRIVATE_KEY=$(cat "${CLIENT_KEY_FILE}")
CLIENT_PUBLIC_KEY=$(cat "${CLIENT_PUB_FILE}")

# Wait for server public key
log_info "Waiting for server public key (${SERVER_KEY_FILE}.pub)..."
TIMEOUT=120
ELAPSED=0
while [ ! -f "${WG_KEYS_DIR}/${SERVER_KEY_FILE}.pub" ]; do
    if [ $ELAPSED -ge $TIMEOUT ]; then
        log_error "Timeout waiting for server public key"
        exit 1
    fi
    sleep 1
    ELAPSED=$((ELAPSED + 1))
    if [ $((ELAPSED % 10)) -eq 0 ]; then
        log_info "Still waiting for server public key... (${ELAPSED}s)"
    fi
done

SERVER_PUBLIC_KEY=$(cat "${WG_KEYS_DIR}/${SERVER_KEY_FILE}.pub")
log_info "Server public key received: ${SERVER_PUBLIC_KEY}"

# Wait for server to be ready (wg0 uses server.ready, others use interface.ready)
if [ "${WG_INTERFACE}" = "wg0" ]; then
    READY_FILE="${WG_KEYS_DIR}/server.ready"
else
    READY_FILE="${WG_KEYS_DIR}/${WG_INTERFACE}.ready"
fi
log_info "Waiting for server to be ready (${READY_FILE})..."
TIMEOUT=60
ELAPSED=0
while [ ! -f "${READY_FILE}" ]; do
    if [ $ELAPSED -ge $TIMEOUT ]; then
        log_warn "Timeout waiting for server ready signal, proceeding anyway..."
        break
    fi
    sleep 1
    ELAPSED=$((ELAPSED + 1))
done

# Resolve server hostname to IP if needed
if echo "${WG_SERVER_ENDPOINT}" | grep -q ":"; then
    SERVER_HOST=$(echo "${WG_SERVER_ENDPOINT}" | cut -d':' -f1)
    SERVER_PORT=$(echo "${WG_SERVER_ENDPOINT}" | cut -d':' -f2)
    
    # Try to resolve hostname
    log_info "Resolving server hostname: ${SERVER_HOST}"
    RESOLVED_IP=$(getent hosts "${SERVER_HOST}" 2>/dev/null | awk '{print $1}' | head -n1)
    if [ -n "${RESOLVED_IP}" ]; then
        WG_SERVER_ENDPOINT="${RESOLVED_IP}:${SERVER_PORT}"
        log_info "Resolved to: ${WG_SERVER_ENDPOINT}"
    fi
fi

# Create WireGuard configuration
log_info "Creating WireGuard client configuration..."
cat > "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF
[Interface]
Address = ${WG_CLIENT_IP}/24
PrivateKey = ${CLIENT_PRIVATE_KEY}

[Peer]
PublicKey = ${SERVER_PUBLIC_KEY}
Endpoint = ${WG_SERVER_ENDPOINT}
AllowedIPs = ${WG_SERVER_IP}/32
PersistentKeepalive = 25
EOF

chmod 600 "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf"

log_info "Client configuration complete"

# Start WireGuard interface
log_info "Starting WireGuard interface ${WG_INTERFACE}..."

# Try wg-quick first, fall back to manual setup
if wg-quick up "${WG_INTERFACE}" 2>/dev/null; then
    log_info "WireGuard interface started with wg-quick"
else
    log_warn "wg-quick failed, attempting manual setup..."
    
    # Check if interface already exists
    if ip link show "${WG_INTERFACE}" > /dev/null 2>&1; then
        log_info "Interface ${WG_INTERFACE} already exists, removing..."
        ip link del "${WG_INTERFACE}" 2>/dev/null || true
    fi
    
    # Create interface
    ip link add dev "${WG_INTERFACE}" type wireguard
    ip addr add "${WG_CLIENT_IP}/24" dev "${WG_INTERFACE}"
    
    # Apply WireGuard configuration
    wg setconf "${WG_INTERFACE}" <(grep -v "^Address" "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" | grep -v "^\[Interface\]" | sed '/^$/d')
    
    # Bring interface up
    ip link set up dev "${WG_INTERFACE}"
    
    log_info "WireGuard interface started manually"
fi

# Show interface status
log_info "WireGuard interface status:"
wg show "${WG_INTERFACE}"

# Signal that client is ready
touch "${WG_KEYS_DIR}/client${CLIENT_ID}.ready"

log_info "WireGuard client setup complete"
log_info "Client IP: ${WG_CLIENT_IP}"
log_info "Connected to: ${WG_SERVER_ENDPOINT}"

# Test connectivity to server
log_info "Testing connectivity to WireGuard server (${WG_SERVER_IP})..."
sleep 2  # Wait for handshake

PING_SUCCESS=false
for i in 1 2 3 4 5; do
    if ping -c 1 -W 2 ${WG_SERVER_IP} > /dev/null 2>&1; then
        PING_SUCCESS=true
        log_info "Ping test successful!"
        break
    fi
    log_warn "Ping attempt $i failed, retrying..."
    sleep 2
done

if [ "$PING_SUCCESS" = false ]; then
    log_warn "Could not ping server, but WireGuard interface is up"
    log_warn "This may be normal if the tunnel is still establishing"
fi

# Keep script running to maintain logs
while true; do
    sleep 30
    if ip link show "${WG_INTERFACE}" > /dev/null 2>&1; then
        HANDSHAKE=$(wg show ${WG_INTERFACE} latest-handshakes 2>/dev/null | awk '{print $2}')
        if [ -n "$HANDSHAKE" ] && [ "$HANDSHAKE" != "0" ]; then
            log_info "WireGuard connected - last handshake: ${HANDSHAKE}s ago"
        else
            log_info "WireGuard interface up - waiting for handshake"
        fi
    else
        log_warn "WireGuard interface is down, attempting restart..."
        wg-quick up "${WG_INTERFACE}" 2>/dev/null || log_error "Failed to restart interface"
    fi
done
