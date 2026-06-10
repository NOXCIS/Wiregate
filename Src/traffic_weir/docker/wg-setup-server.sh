#!/bin/bash
# WireGuard Server Setup Script for traffic-weir testing
# Sets up WireGuard server interface with support for multiple peers

set -e

# Configuration
WG_INTERFACE="${WG_INTERFACE:-wg0}"
WG_LISTEN_PORT="${WG_LISTEN_PORT:-51820}"
WG_SERVER_IP="${WG_SERVER_IP:-10.0.0.1}"
WG_SUBNET="${WG_SUBNET:-10.0.0.0/24}"
WG_KEYS_DIR="${WG_KEYS_DIR:-/wg-keys}"
WG_CONFIG_DIR="/etc/wireguard"
NUM_PEERS="${NUM_PEERS:-1}"

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[WG-SERVER]${NC} $1"; }
log_warn() { echo -e "${YELLOW}[WG-SERVER]${NC} $1"; }
log_error() { echo -e "${RED}[WG-SERVER]${NC} $1"; }

# Ensure required directories exist
mkdir -p "${WG_KEYS_DIR}"
mkdir -p "${WG_CONFIG_DIR}"

log_info "Starting WireGuard server setup..."
log_info "  Interface: ${WG_INTERFACE}"
log_info "  Listen Port: ${WG_LISTEN_PORT}"
log_info "  Server IP: ${WG_SERVER_IP}"
log_info "  Number of Peers: ${NUM_PEERS}"

# Determine key file prefix based on interface (wg0 uses 'server', others use 'interface-server')
if [ "${WG_INTERFACE}" = "wg0" ]; then
    KEY_PREFIX="server"
else
    KEY_PREFIX="${WG_INTERFACE}-server"
fi

# Generate server keys if they don't exist
if [ ! -f "${WG_KEYS_DIR}/${KEY_PREFIX}.key" ]; then
    log_info "Generating server keys (${KEY_PREFIX})..."
    wg genkey > "${WG_KEYS_DIR}/${KEY_PREFIX}.key"
    wg pubkey < "${WG_KEYS_DIR}/${KEY_PREFIX}.key" > "${WG_KEYS_DIR}/${KEY_PREFIX}.pub"
    chmod 600 "${WG_KEYS_DIR}/${KEY_PREFIX}.key"
    log_info "Server public key: $(cat ${WG_KEYS_DIR}/${KEY_PREFIX}.pub)"
else
    log_info "Using existing server keys (${KEY_PREFIX})"
    log_info "Server public key: $(cat ${WG_KEYS_DIR}/${KEY_PREFIX}.pub)"
fi

SERVER_PRIVATE_KEY=$(cat "${WG_KEYS_DIR}/${KEY_PREFIX}.key")
SERVER_PUBLIC_KEY=$(cat "${WG_KEYS_DIR}/${KEY_PREFIX}.pub")

# Create base WireGuard configuration (without peers initially)
log_info "Creating WireGuard server configuration..."
cat > "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF
[Interface]
Address = ${WG_SERVER_IP}/24
ListenPort = ${WG_LISTEN_PORT}
PrivateKey = ${SERVER_PRIVATE_KEY}
EOF

chmod 600 "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf"

# Signal that server configuration is ready
# wg0 uses server.ready, other interfaces use interface.ready
if [ "${WG_INTERFACE}" = "wg0" ]; then
    READY_FILE="${WG_KEYS_DIR}/server.ready"
else
    READY_FILE="${WG_KEYS_DIR}/${WG_INTERFACE}.ready"
fi
touch "${READY_FILE}"
log_info "Server configuration complete (${READY_FILE})"

# Start WireGuard interface FIRST (before waiting for clients)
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
    ip addr add "${WG_SERVER_IP}/24" dev "${WG_INTERFACE}"
    
    # Apply WireGuard configuration
    wg setconf "${WG_INTERFACE}" <(grep -v "^Address" "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" | grep -v "^\[Interface\]" | sed '/^$/d')
    
    # Bring interface up
    ip link set up dev "${WG_INTERFACE}"
    
    log_info "WireGuard interface started manually"
fi

# Determine client key prefix based on interface (wg0 uses 'client', others use 'interface-client')
if [ "${WG_INTERFACE}" = "wg0" ]; then
    CLIENT_KEY_PREFIX="client"
    PEER_INFO_PREFIX="peer"
else
    CLIENT_KEY_PREFIX="${WG_INTERFACE}-client"
    PEER_INFO_PREFIX="${WG_INTERFACE}-peer"
fi

# Function to add a peer dynamically
add_peer() {
    local peer_id=$1
    local client_ip=$2
    local client_pub_file="${WG_KEYS_DIR}/${CLIENT_KEY_PREFIX}${peer_id}.pub"
    
    if [ ! -f "${client_pub_file}" ]; then
        return 1
    fi
    
    # Check if already added
    if [ -f "${WG_KEYS_DIR}/${PEER_INFO_PREFIX}${peer_id}.info" ]; then
        return 0
    fi
    
    local client_public_key=$(cat "${client_pub_file}")
    log_info "Client ${peer_id} public key received: ${client_public_key}"
    
    # Add peer dynamically to running interface
    wg set "${WG_INTERFACE}" peer "${client_public_key}" allowed-ips "${client_ip}/32"
    
    # Update config file for persistence
    cat >> "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF

[Peer]
# Client ${peer_id}
PublicKey = ${client_public_key}
AllowedIPs = ${client_ip}/32
EOF

    log_info "Added peer ${peer_id} with IP ${client_ip}"
    
    # Save peer info for traffic-weir
    echo "${client_public_key}:${client_ip}" > "${WG_KEYS_DIR}/${PEER_INFO_PREFIX}${peer_id}.info"
    
    return 0
}

# Extract subnet base from server IP (e.g., 10.0.0.1 -> 10.0.0, 10.1.0.1 -> 10.1.0)
SUBNET_BASE=$(echo "${WG_SERVER_IP}" | sed 's/\.[0-9]*$//')

# Watch for client keys and add them dynamically (non-blocking)
add_peers_dynamically() {
    for i in $(seq 1 ${NUM_PEERS}); do
        client_ip="${SUBNET_BASE}.$((i + 1))"
        add_peer "${i}" "${client_ip}" || true
    done
}

# Show interface status
log_info "WireGuard interface status:"
wg show "${WG_INTERFACE}"

# Start iperf3 server for bandwidth testing
log_info "Starting iperf3 server on ${WG_SERVER_IP}..."
iperf3 -s -D --bind "${WG_SERVER_IP}" 2>/dev/null || log_warn "iperf3 may already be running"

log_info "WireGuard server setup complete"
log_info "Server IP: ${WG_SERVER_IP}"
log_info "Listening on UDP port: ${WG_LISTEN_PORT}"

# Function to dynamically add new peers
add_dynamic_peer() {
    local peer_pub_key=$1
    local peer_ip=$2
    
    log_info "Adding dynamic peer: ${peer_ip}"
    wg set "${WG_INTERFACE}" peer "${peer_pub_key}" allowed-ips "${peer_ip}/32"
    
    # Update config file
    cat >> "${WG_CONFIG_DIR}/${WG_INTERFACE}.conf" << EOF

[Peer]
# Dynamic peer
PublicKey = ${peer_pub_key}
AllowedIPs = ${peer_ip}/32
EOF
}

# Watch for new peer scripts
watch_for_peers() {
    local peer_script_pattern="${WG_KEYS_DIR}/add-peer-*.sh"
    for peer_script in ${peer_script_pattern}; do
        if [ -f "${peer_script}" ] && [ -x "${peer_script}" ]; then
            local script_name=$(basename "${peer_script}")
            log_info "Found peer addition script: ${script_name}"
            if bash "${peer_script}" 2>&1; then
                log_info "Successfully added peer from ${script_name}"
                rm -f "${peer_script}"
            else
                log_warn "Failed to add peer from ${script_name}"
            fi
        fi
    done
}

# Keep script running to maintain logs and watch for new peers
ITERATION=0
while true; do
    # Watch for new peers (both dynamic and expected clients)
    add_peers_dynamically
    watch_for_peers
    
    # Log status every 30 seconds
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
