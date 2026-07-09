#!/bin/bash
# =============================================================================
# WireGate Multi-Client Integration Test — live compose stack
# =============================================================================
#
# Exercises the multi-config / role-based / real-WireGuard-tunnel idea against
# the LIVE `wiregate` container, using the single WireGuard client sidecar from
# docker-compose.test.yml (wiregate-test-client).
#
# For each role config it:
#   1. creates the config via the API (with a known keypair),
#   2. ensures the server interface is up,
#   3. registers a client peer,
#   4. brings the tunnel up inside the client sidecar (wg-quick),
#   5. verifies the handshake and pings the server's tunnel address.
#
# No bespoke server/client fleet is spawned — everything runs against the
# production image brought up by docker compose.
#
# Usage:
#   scripts/multi_client_test.sh              # full suite (tunnels)
#   scripts/multi_client_test.sh --api-only   # skip the WireGuard tunnel checks
#
# Environment:
#   NO_LIFECYCLE=1   Never bring the stack up; run against TEST_APP_URL as-is
#   TEST_USERNAME / TEST_PASSWORD   Dashboard creds (default: WGD_USER/WGD_PASS)
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"

API_ONLY=0
for arg in "$@"; do
    case "$arg" in
        --api-only) API_ONLY=1 ;;
    esac
done

export COOKIE_FILE="${COOKIE_FILE:-/tmp/wg_multi_cookies.txt}"
export CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wg_multi_csrf.txt}"

source "$SCRIPT_DIR/test_helpers.sh"

init_suite "multi_client"

# Server WireGuard endpoint as seen from the client sidecar (compose DNS name).
SERVER_HOST="${WG_SERVER_HOST:-wiregate}"

# role → config name / address / server listen port (within the published
# 4430-4433/udp range so the client can reach it over the compose network).
CONFIGS=(
    "Admins   mc_admins   10.99.1.1/24   4430   10.99.1.2"
    "Members  mc_members  10.99.2.1/24   4431   10.99.2.2"
    "Guests   mc_guests   10.99.3.1/24   4432   10.99.3.2"
)

CREATED_CONFIGS=()

cleanup() {
    client_wg_down wg0
    for cfg in "${CREATED_CONFIGS[@]:-}"; do
        api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}" >/dev/null 2>&1 || true
    done
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}
trap cleanup EXIT

# ── Boot / health ────────────────────────────────────────────────────────────
if ! compose_wait_healthy 5; then
    if [ "${NO_LIFECYCLE:-0}" = "1" ]; then
        echo -e "${RED}No healthy WireGate at ${TEST_APP_URL} (NO_LIFECYCLE=1).${NC}" >&2
        exit 1
    fi
    compose_up
    compose_wait_healthy 180 || { echo -e "${RED}WireGate never became healthy.${NC}" >&2; exit 1; }
fi

echo ""
echo "=== Authenticating ==="
authenticate || { echo -e "${RED}Authentication failed${NC}" >&2; exit 1; }
test_pass "Authenticate against live dashboard"

# Choose ListenPorts that don't collide with existing configs (the default
# zones occupy the published 4430-4433 range).
api GET "/api/getConfigurations"
USED_PORTS="$(printf '%s' "$HTTP_BODY" | grep -oE '"ListenPort"[[:space:]]*:[[:space:]]*[0-9]+' | grep -oE '[0-9]+$')"
next_free_port() {
    local p="$1"
    while [ "$p" -le 65535 ]; do
        if ! printf '%s\n' "$USED_PORTS" | grep -qx "$p"; then
            echo "$p"
            return 0
        fi
        p=$((p + 1))
    done
    echo "ERROR: no free port in range $1-65535" >&2
    return 1
}
PORT_BASE=51830

# Tunnel checks require the WireGuard client sidecar.
TUNNELS=1
if [ "$API_ONLY" = "1" ]; then
    TUNNELS=0
elif ! client_running; then
    TUNNELS=0
    if [ -n "${CI:-}" ]; then
        # The test-client sidecar is unconditional in docker-compose.test.yml (no
        # profile gating), so under CI a missing client means the tunnel coverage
        # would silently vanish — fail loudly instead of green-skipping.
        test_fail "WireGuard client sidecar running (CI)" \
            "${WG_TEST_CLIENT} not running under CI — multi-client tunnel checks would silently skip"
    else
        echo -e "${YELLOW}Client sidecar (${WG_TEST_CLIENT}) not running — tunnel checks will skip.${NC}" >&2
        echo "Start it with: docker compose -f docker-compose.yml -f docker-compose.test.yml up -d test-client" >&2
    fi
fi

# ensure_config_up NAME — bring the server interface up if it isn't already.
ensure_config_up() {
    local name="$1"
    api GET "/api/getWireguardConfigurationInfo?configurationName=${name}"
    if [ "$(json_field "Status")" != "true" ]; then
        api GET "/api/toggleConfiguration/?configurationName=${name}"
    fi
}

# ── Per-role: create config, register peer, bring tunnel up ──────────────────
for entry in "${CONFIGS[@]}"; do
    read -r role cfg addr _static_port _unused <<< "$entry"
    # Derive everything from the server interface address so the ping target is
    # the server's real tunnel IP (the config's own address), not an unrelated
    # host in the subnet.
    srv_ip="${addr%/*}"          # e.g. 10.99.1.1
    subnet="${srv_ip%.*}"        # e.g. 10.99.1
    client_ip="${subnet}.50"     # e.g. 10.99.1.50
    port="$(next_free_port "$PORT_BASE")"
    USED_PORTS="${USED_PORTS}
${port}"
    PORT_BASE=$((port + 1))

    echo ""
    echo "=== Role ${role} (config ${cfg}, port ${port}) ==="

    # Server keypair (we keep the public key to point the client at the server).
    srv_priv="$(client_genkey)"
    srv_pub="$(client_pubkey "$srv_priv")"

    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${cfg}\",\"Address\":\"${addr}\",\"ListenPort\":${port},\"PrivateKey\":\"${srv_priv}\",\"PublicKey\":\"${srv_pub}\",\"Protocol\":\"wireguard\",\"Dns\":\"1.1.1.1\",\"Mtu\":1420,\"Table\":\"auto\"}"
    if assert_ok "Create config ${cfg} (port ${port})"; then
        CREATED_CONFIGS+=("$cfg")
    else
        continue
    fi

    # Client peer keypair.  Register the peer BEFORE bringing the interface up
    # so wg-quick loads it into the kernel immediately (adding it to an already
    # up interface only reaches the kernel on WireGate's periodic re-sync,
    # which delays return routing through the tunnel).
    peer_priv="$(client_genkey)"
    peer_pub="$(client_pubkey "$peer_priv")"

    api POST "/api/addPeers/${cfg}" \
        "{\"public_key\":\"${peer_pub}\",\"allowed_ips\":[\"${client_ip}/32\"],\"name\":\"${role}-client\",\"keepalive\":25,\"mtu\":1420,\"DNS\":\"1.1.1.1\"}"
    assert_ok "Register ${role} client peer on ${cfg}"

    ensure_config_up "$cfg"

    if [ "$TUNNELS" != "1" ]; then
        test_skip "Tunnel handshake (${role})" "tunnel checks disabled / no client sidecar"
        continue
    fi

    # Bring the tunnel up in the client sidecar, pointed at the live server.
    client_wg_down wg0
    wg_conf="[Interface]
PrivateKey = ${peer_priv}
Address = ${client_ip}/32
DNS = 1.1.1.1
MTU = 1420

[Peer]
PublicKey = ${srv_pub}
Endpoint = ${SERVER_HOST}:${port}
AllowedIPs = ${subnet}.0/24
PersistentKeepalive = 25"

    if client_wg_up "$wg_conf" wg0 >/dev/null 2>&1; then
        test_pass "wg-quick up (${role})"
    else
        test_fail "wg-quick up (${role})" "tunnel interface did not come up in ${WG_TEST_CLIENT}"
        continue
    fi

    handshake_ok=0
    for _ in 1 2 3; do
        sleep 3
        if client_handshake_ok wg0; then handshake_ok=1; break; fi
    done
    if [ "$handshake_ok" = "1" ]; then
        test_pass "WireGuard handshake (${role})"
    else
        echo "  wg show wg0:" >&2; client_wg_show wg0 >&2
        test_fail "WireGuard handshake (${role})" "no handshake with the live server on :${port}"
    fi

    # Verify end-to-end tunnel traffic: the server pings the client's tunnel IP
    # via the dashboard ping API (/api/ping/execute).  Traffic traverses the
    # WireGuard interface and the client kernel auto-replies, proving the data
    # path end to end.  (The minimal wiregate image ships no ping binary, so we
    # drive ICMP from the server's icmplib-backed API instead.)
    ping_ok=0
    client_ip_enc=$(urlencode "${client_ip}")
    for _ in $(seq 1 6); do
        api GET "/api/ping/execute?ipAddress=${client_ip_enc}&count=2"
        if [ "$HTTP_STATUS" = "200" ]; then
            alive=$(json_field "is_alive")
            recv=$(json_field "package_received")
            if [ "$alive" = "true" ] || { [ -n "$recv" ] && [ "${recv%.*}" -gt 0 ] 2>/dev/null; }; then
                ping_ok=1; break
            fi
        fi
        sleep 2
    done
    if [ "$ping_ok" = "1" ]; then
        test_pass "Tunnel traffic end-to-end (server → client ${client_ip})"
    else
        test_fail "Tunnel traffic end-to-end (server → client ${client_ip})" "ICMP through the tunnel failed"
    fi

    client_wg_down wg0
done

# ── Cleanup happens in the EXIT trap ─────────────────────────────────────────
echo ""
finish_suite "Multi-Client Integration (live)"
exit $?
