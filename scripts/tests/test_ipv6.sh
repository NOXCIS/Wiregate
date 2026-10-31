#!/bin/bash
# =============================================================================
# IPv6 / dual-stack coverage (jq-free, logged, strict) — live compose stack
# =============================================================================
#
# Every other config/peer suite hard-codes IPv4-only addresses, leaving the
# IPv6 / dual-stack code paths (AddressV6, ipv6 AllowedIPs) untested even though
# the compose network assigns 2001:db8:abc::/64 and the app handles v6.  This
# suite closes that gap by creating a DUAL-STACK configuration + peer through
# the live API on the production image and verifying, against BOTH the API and
# the on-disk config file (docker exec — filesystem truth), that the IPv6
# address and IPv6 AllowedIPs are created and persisted correctly.
#
# It also exercises the server-side IPv6 ping path (/api/ping/execute with a v6
# target) — the minimal image ships no `ping` binary, so ICMP is driven through
# the dashboard API exactly like multi_client_test.sh / mesh_server_test.sh.
# The ping is asserted well-formed (the v6 code path handled the request) rather
# than requiring a live reply, so the suite stays robust across simple + scale.
# =============================================================================
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "ipv6"

echo "=========================================="
echo "IPv6 / Dual-Stack API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

if ! check_container; then
    if [ -n "${CI:-}" ]; then
        test_fail "IPv6 dual-stack suite" "wiregate container not available for docker exec verification"
    else
        test_skip "IPv6 dual-stack suite" "wiregate container not available"
    fi
    finish_suite "IPv6 / Dual-Stack API"
    exit $?
fi

# ── Unique dual-stack addressing (avoid collisions across simple/scale) ──────
octet=$(test_random_subnet_octet)
# ULA v6 prefix with a per-run hex segment so parallel/repeat runs don't clash.
v6seg=$(printf '%x' $(( (RANDOM * RANDOM + ${BASHPID:-$$}) % 65536 )))
V4_SRV="10.${octet}.0.1/24"
V6_PREFIX="fd6c:${v6seg}::"
V6_SRV="${V6_PREFIX}1/64"
V4_PEER="10.${octet}.0.2/32"
V6_PEER="${V6_PREFIX}2/128"
V6_PING_TARGET="${V6_PREFIX}1"

cfg="TV6_$(date +%s | cut -c6-)"
port=$(( 52800 + (RANDOM % 700) ))
created=0
cleanup() {
    [ "$created" = "1" ] || return 0
    api GET "/api/toggleConfiguration/?configurationName=${cfg}" >/dev/null 2>&1
    api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}" >/dev/null 2>&1
}
trap cleanup EXIT

# ── Create a dual-stack configuration (v4 + v6 Address) ──────────────────────
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${cfg}\",\"Address\":\"${V4_SRV},${V6_SRV}\",\"ListenPort\":${port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if assert_ok "Create dual-stack configuration (v4 + v6)"; then
    created=1
    sleep 1
else
    test_skip "All remaining IPv6 tests" "could not create dual-stack configuration ($(_ctx))"
    finish_suite "IPv6 / Dual-Stack API"
    exit $?
fi
echo "Created dual-stack config: ${cfg} (${V4_SRV}, ${V6_SRV})"
echo ""

# ── On-disk config file carries both the v4 and v6 interface address ─────────
content=""
for _ in 1 2 3 4 5; do
    content=$(container_exec "cat /etc/wireguard/${cfg}.conf" 2>/dev/null)
    [ -n "$content" ] && break
    sleep 1
done
if [ -n "$content" ] \
   && echo "$content" | grep -q "10\.${octet}\.0\.1/24" \
   && echo "$content" | grep -qi "${V6_PREFIX}1/64"; then
    test_pass "Config file Address contains both IPv4 and IPv6"
else
    test_fail "Config file Address contains both IPv4 and IPv6" \
        "v4 or v6 address missing from ${cfg}.conf; file: $(printf '%s' "$content" | tr '\n' ' ' | cut -c1-200)"
fi

# ── API reports the IPv6 address back ────────────────────────────────────────
api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
if assert_ok "Get dual-stack configuration info"; then
    if body_contains "${V6_PREFIX}1"; then
        test_pass "API reflects the IPv6 interface address"
    else
        test_fail "API reflects the IPv6 interface address" \
            "IPv6 address ${V6_PREFIX}1 not present in configuration info ($(_ctx))"
    fi
fi
echo ""

# ── Add a dual-stack peer (IPv4 + IPv6 AllowedIPs) ───────────────────────────
peer_priv="$(client_genkey 2>/dev/null)"
PEER_KEY=""
[ -n "$peer_priv" ] && PEER_KEY="$(client_pubkey "$peer_priv" 2>/dev/null)"

if [ -z "$PEER_KEY" ]; then
    # No client sidecar to mint a key — fall back to bulkAdd (still v4-only keys)
    # then rely on the config-level v6 assertions above.  Under CI the sidecar is
    # always present, so require a real dual-stack peer there.
    if [ -n "${CI:-}" ]; then
        test_fail "Add dual-stack peer (v4 + v6 AllowedIPs)" \
            "could not mint a peer key via ${WG_TEST_CLIENT} under CI"
    else
        test_skip "Add dual-stack peer (v4 + v6 AllowedIPs)" "no client sidecar to mint a key"
    fi
else
    api POST "/api/addPeers/${cfg}" \
        "{\"public_key\":\"${PEER_KEY}\",\"allowed_ips\":[\"${V4_PEER}\",\"${V6_PEER}\"],\"name\":\"ipv6-peer\",\"keepalive\":25,\"mtu\":1420,\"DNS\":\"1.1.1.1\"}"
    if assert_ok "Add dual-stack peer (v4 + v6 AllowedIPs)"; then
        sleep 1
        # Filesystem truth: the peer's AllowedIPs must include the v6 /128.
        peer_conf=$(container_exec "cat /etc/wireguard/${cfg}.conf" 2>/dev/null)
        if printf '%s' "$peer_conf" | grep -qi "${V6_PREFIX}2/128"; then
            test_pass "Peer IPv6 AllowedIPs persisted to config file"
        else
            test_fail "Peer IPv6 AllowedIPs persisted to config file" \
                "${V6_PREFIX}2/128 not found in ${cfg}.conf peer section"
        fi
        # API read-back should also surface the v6 allowed IP.
        api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
        if body_contains "${V6_PREFIX}2"; then
            test_pass "API reflects the peer IPv6 AllowedIPs"
        else
            test_fail "API reflects the peer IPv6 AllowedIPs" \
                "${V6_PREFIX}2 not present in configuration info ($(_ctx))"
        fi
    fi
fi
echo ""

# ── Bring the dual-stack interface up + exercise the IPv6 ping path ──────────
echo "── IPv6 interface + server-side ping path ───────────────────────────────"
api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
if [ "$(json_field "Status")" != "true" ]; then
    api GET "/api/toggleConfiguration/?configurationName=${cfg}"
    sleep 2
fi
# Interface should carry the v6 address in the kernel once up (best-effort:
# absence may just mean the host disabled IPv6 on wg links — asserted softly).
if container_exec "ip -6 addr show ${cfg} 2>/dev/null | grep -qi '${V6_PREFIX%::}'"; then
    test_pass "IPv6 address present on the ${cfg} interface (kernel)"
else
    echo "  note: v6 address not visible on ${cfg} via 'ip -6 addr' (host IPv6 on wg links may be off)"
fi

# Server-side IPv6 ping through the dashboard API (icmplib) — verify the v6 code
# path handles the request and returns well-formed JSON.
api GET "/api/ping/execute?ipAddress=${V6_PING_TARGET}&count=1"
if assert_well_formed "IPv6 ping executes via /api/ping/execute"; then
    alive=$(json_field is_alive)
    [ "$alive" = "true" ] && echo "  (IPv6 ping to ${V6_PING_TARGET} replied — data path live)"
fi

finish_suite "IPv6 / Dual-Stack API"
exit $?
