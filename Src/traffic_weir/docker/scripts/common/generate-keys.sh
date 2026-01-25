#!/bin/bash
# Generate WireGuard/AmneziaWG key pair
# Usage: generate-keys.sh <key_base_path> [wg|awg]
# Example: generate-keys.sh /wg-keys/server wg
#          Creates /wg-keys/server.key and /wg-keys/server.pub

set -e

KEY_BASE="$1"
PROTOCOL="${2:-wg}"

if [ -z "$KEY_BASE" ]; then
    echo "Usage: $0 <key_base_path> [wg|awg]"
    exit 1
fi

# Determine which tool to use
if [ "$PROTOCOL" = "awg" ] && command -v awg &> /dev/null; then
    WG_CMD="awg"
else
    WG_CMD="wg"
fi

# Generate keys if they don't exist
if [ ! -f "${KEY_BASE}.key" ]; then
    echo "Generating ${PROTOCOL} keys at ${KEY_BASE}..."
    $WG_CMD genkey > "${KEY_BASE}.key"
    $WG_CMD pubkey < "${KEY_BASE}.key" > "${KEY_BASE}.pub"
    chmod 600 "${KEY_BASE}.key"
    chmod 644 "${KEY_BASE}.pub"
    echo "Keys generated successfully"
else
    echo "Keys already exist at ${KEY_BASE}"
fi

# Output public key
cat "${KEY_BASE}.pub"
