#!/bin/bash
# WireGuard Interface Setup Script
# Sets up an additional WireGuard interface on the server
# Usage: WG_INTERFACE=wg1 WG_LISTEN_PORT=51821 WG_SERVER_IP=10.1.0.1 ./wg-setup-interface.sh

set -e

# Configuration (must be provided via environment)
WG_INTERFACE="${WG_INTERFACE:?WG_INTERFACE must be set}"
WG_LISTEN_PORT="${WG_LISTEN_PORT:?WG_LISTEN_PORT must be set}"
WG_SERVER_IP="${WG_SERVER_IP:?WG_SERVER_IP must be set}"
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
WG_CONFIG_DIR="/etc/wireguard"
NUM_PEERS="${NUM_PEERS:-1}"
PEER_OFFSET="${PEER_OFFSET:-0}"  # For multi-interface, offset client IDs

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[WG-${WG_INTERFACE}]${NC} $1"; }
log_warn() { echo -e "${YELLOW}[WG-${WG_INTERFACE}]${NC} $1"; }
log_error() { echo -e "${RED}[WG-${WG_INTERFACE}]${NC} $1"; }

# Ensure required directories exist
mkdir -p "${WG_KEYS_DIR}"
mkdir -p "${WG_CONFIG_DIR}"

log_info "Setting up WireGuard interface..."
log_info "  Interface: ${WG_INTERFACE}"
log_info "  Listen Port: ${WG_LISTEN_PORT}"
log_info "  Server IP: ${WG_SERVER_IP}"
log_info "  Number of Peers: ${NUM_PEERS}"
log_info "  Peer Offset: ${PEER_OFFSET}"

# Generate server keys for this interface if they don't exist
KEY_PREFIX="${WG_INTERFACE}-server"
if [ ! -f "${WG_KEYS_DIR}/${KEY_PREFIX}.key" ]; then
    log_info "Generating keys for ${WG_INTERFACE}..."
    wg genkey > "${WG_KEYS_DIR}/${KEY_PREFIX}.key"
    wg pubkey < "${WG_KEYS_DIR}/${KEY_PREFIX}.key" > "${WG_KEYS_DIR}/${KEY_PREFIX}.pub"
    chmod 600 "${WG_KEYS_DIR}/${KEY_PREFIX}.key"
    log_info "Public key: $(cat ${WG_KEYS_DIR}/${KEY_PREFIX}.pub)"
else
    log_info "Using existing keys for ${WG_INTERFACE}"
fi

SERVER_PRIVATE_KEY=$(cat "${WG_KEYS_DIR}/${KEY_PREFIX}.key")
SERVER_PUBLIC_KEY=$(cat "${WG_KEYS_DIR}/${KEY_PREFIX}.pub")

# Create WireGuard configuration
log_info "Creating WireGuard configuration..."
cat > "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF
[Interface]
Address = ${WG_SERVER_IP}/24
ListenPort = ${WG_LISTEN_PORT}
PrivateKey = ${SERVER_PRIVATE_KEY}
EOF

chmod 600 "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf"

# Signal that this interface's configuration is ready
touch "${WG_KEYS_DIR}/${WG_INTERFACE}.ready"

# Start WireGuard interface
log_info "Starting WireGuard interface ${WG_INTERFACE}..."

if wg-quick up "${WG_INTERFACE}" 2>/dev/null; then
    log_info "WireGuard interface started with wg-quick"
else
    log_warn "wg-quick failed, attempting manual setup..."
    
    if ip link show "${WG_INTERFACE}" > /dev/null 2>&1; then
        log_info "Interface ${WG_INTERFACE} already exists, removing..."
        ip link del "${WG_INTERFACE}" 2>/dev/null || true
    fi
    
    ip link add dev "${WG_INTERFACE}" type wireguard
    ip addr add "${WG_SERVER_IP}/24" dev "${WG_INTERFACE}"
    wg setconf "${WG_INTERFACE}" <(grep -v "^Address" "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" | grep -v "^\[Interface\]" | sed '/^$/d')
    ip link set up dev "${WG_INTERFACE}"
    
    log_info "WireGuard interface started manually"
fi

# Start iperf3 server for this interface
log_info "Starting iperf3 server on ${WG_SERVER_IP}..."
iperf3 -s -D --bind "${WG_SERVER_IP}" -p $((5201 + PEER_OFFSET)) 2>/dev/null || log_warn "iperf3 may already be running"

# Function to add a peer dynamically
add_peer() {
    local peer_id=$1
    local client_ip=$2
    local actual_client_id=$((peer_id + PEER_OFFSET))
    local client_pub_file="${WG_KEYS_DIR}/${WG_INTERFACE}-client${peer_id}.pub"
    
    if [ ! -f "${client_pub_file}" ]; then
        return 1
    fi
    
    # Check if already added
    if [ -f "${WG_KEYS_DIR}/${WG_INTERFACE}-peer${peer_id}.info" ]; then
        return 0
    fi
    
    local client_public_key=$(cat "${client_pub_file}")
    log_info "Client ${peer_id} public key received: ${client_public_key}"
    
    wg set "${WG_INTERFACE}" peer "${client_public_key}" allowed-ips "${client_ip}/32"
    
    cat >> "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF

[Peer]
# Client ${peer_id}
PublicKey = ${client_public_key}
AllowedIPs = ${client_ip}/32
EOF

    log_info "Added peer ${peer_id} with IP ${client_ip}"
    echo "${client_public_key}:${client_ip}" > "${WG_KEYS_DIR}/${WG_INTERFACE}-peer${peer_id}.info"
    
    return 0
}

# Extract subnet base from server IP (e.g., 10.1.0.1 -> 10.1.0)
SUBNET_BASE=$(echo "${WG_SERVER_IP}" | sed 's/\.[0-9]*$//')

# Watch for client keys and add them dynamically
add_peers_dynamically() {
    for i in $(seq 1 ${NUM_PEERS}); do
        client_ip="${SUBNET_BASE}.$((i + 1))"
        add_peer "${i}" "${client_ip}" || true
    done
}

log_info "WireGuard interface ${WG_INTERFACE} setup complete"
log_info "Server IP: ${WG_SERVER_IP}"
log_info "Listening on UDP port: ${WG_LISTEN_PORT}"

# Keep watching for peers
ITERATION=0
while true; do
    add_peers_dynamically
    
    if [ $((ITERATION % 6)) -eq 0 ]; then
        if ip link show "${WG_INTERFACE}" > /dev/null 2>&1; then
            HANDSHAKES=$(wg show "${WG_INTERFACE}" latest-handshakes 2>/dev/null | head -3 || echo "no handshakes")
            log_info "${WG_INTERFACE} is up - handshakes: ${HANDSHAKES}"
        else
            log_warn "${WG_INTERFACE} is down, attempting restart..."
            wg-quick up "${WG_INTERFACE}" 2>/dev/null || log_error "Failed to restart ${WG_INTERFACE}"
        fi
    fi
    
    sleep 5
    ITERATION=$((ITERATION + 1))
done
