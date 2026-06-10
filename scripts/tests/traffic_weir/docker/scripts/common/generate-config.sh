#!/bin/bash
# Generate WireGuard/AmneziaWG configuration
# Usage: generate-config.sh <role> <interface> <protocol> <options...>
#
# Server: generate-config.sh server wg0 wg <listen_port> <server_ip> <private_key>
# Client: generate-config.sh client wg0 wg <server_endpoint> <client_ip> <server_ip> <private_key> <server_pubkey>

set -e

ROLE="$1"
INTERFACE="$2"
PROTOCOL="${3:-wg}"  # wg or awg
shift 3

AWG_PARAMS_FILE="/wg-keys/awg-params.env"
CONFIG_DIR="/etc/wireguard"
mkdir -p "$CONFIG_DIR"

# Load AWG params if needed
if [ "$PROTOCOL" = "awg" ] && [ -f "$AWG_PARAMS_FILE" ]; then
    source "$AWG_PARAMS_FILE"
fi

generate_server_config() {
    local listen_port="$1"
    local server_ip="$2"
    local private_key="$3"
    
    local config_file="${CONFIG_DIR}/${INTERFACE}.conf"
    
    cat > "$config_file" << EOF
[Interface]
Address = ${server_ip}/24
ListenPort = ${listen_port}
PrivateKey = ${private_key}
EOF

    # Add AWG parameters if using AmneziaWG
    if [ "$PROTOCOL" = "awg" ]; then
        cat >> "$config_file" << EOF
Jc = ${AWG_JC:-4}
Jmin = ${AWG_JMIN:-50}
Jmax = ${AWG_JMAX:-1000}
S1 = ${AWG_S1:-52}
S2 = ${AWG_S2:-52}
H1 = ${AWG_H1:-1234567890}
H2 = ${AWG_H2:-1234567890}
H3 = ${AWG_H3:-1234567890}
H4 = ${AWG_H4:-1234567890}
EOF
    fi
    
    chmod 600 "$config_file"
    echo "$config_file"
}

generate_client_config() {
    local server_endpoint="$1"
    local client_ip="$2"
    local server_ip="$3"
    local private_key="$4"
    local server_pubkey="$5"
    local mtu="${6:-1420}"
    
    local config_file="${CONFIG_DIR}/${INTERFACE}.conf"
    
    cat > "$config_file" << EOF
[Interface]
Address = ${client_ip}/24
PrivateKey = ${private_key}
MTU = ${mtu}
EOF

    # Add AWG parameters if using AmneziaWG
    if [ "$PROTOCOL" = "awg" ]; then
        cat >> "$config_file" << EOF
Jc = ${AWG_JC:-4}
Jmin = ${AWG_JMIN:-50}
Jmax = ${AWG_JMAX:-1000}
S1 = ${AWG_S1:-52}
S2 = ${AWG_S2:-52}
H1 = ${AWG_H1:-1234567890}
H2 = ${AWG_H2:-1234567890}
H3 = ${AWG_H3:-1234567890}
H4 = ${AWG_H4:-1234567890}
EOF
    fi
    
    cat >> "$config_file" << EOF

[Peer]
PublicKey = ${server_pubkey}
AllowedIPs = ${server_ip}/32, 0.0.0.0/0
Endpoint = ${server_endpoint}
PersistentKeepalive = 25
EOF
    
    chmod 600 "$config_file"
    echo "$config_file"
}

# Main
case "$ROLE" in
    server)
        generate_server_config "$@"
        ;;
    client)
        generate_client_config "$@"
        ;;
    *)
        echo "Unknown role: $ROLE"
        echo "Usage: $0 <server|client> <interface> <protocol> <options...>"
        exit 1
        ;;
esac
