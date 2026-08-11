#!/bin/bash
# =============================================================================
# Traffic-weir rate-limit API tests — live compose stack
# =============================================================================
#
# Drives the rate-limit API surface against the LIVE `wiregate` container (which
# ships the real traffic-weir binary) and verifies REAL kernel enforcement:
#
#   • the API set/get/remove round-trip,
#   • the actual `tc` qdisc + class rates traffic-weir programmed on the
#     interface (deterministic kernel state, not a mock), across the HTB and
#     HFSC schedulers, and
#   • a real WireGuard tunnel from the client sidecar to the shaped interface
#     (handshake + ICMP to the server's tunnel address, before and after the
#     limit is applied).
#
# The host/kernel is expected to support tc shaping (htb/hfsc) and the client
# sidecar carries wireguard-tools, so these run for real with no capability
# gating.  The traffic-weir source-level Go unit tests under
# scripts/tests/traffic_weir/ are independent of this suite and unchanged.
# =============================================================================

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "rate_limit"

echo "=========================================="
echo "Traffic-Weir Rate-Limit API Tests (live)"
echo "=========================================="

RL_CONFIG="rl_$(date +%s | cut -c6-)"
RL_PORT=""   # chosen dynamically after auth (see below) to avoid collisions
RL_SUBNET="10.77.0"
RL_CLIENT_IP="${RL_SUBNET}.50"
RL_SERVER_IP="${RL_SUBNET}.1"
RL_UPLOAD=1000     # Kbps (traffic-weir unit) → 1Mbit
RL_DOWNLOAD=2000   # Kbps → 2Mbit (appears as "2Mbit" in the tc class)
RL_CLEANUP_DONE=0

rl_cleanup() {
    [ "$RL_CLEANUP_DONE" = "1" ] && return
    RL_CLEANUP_DONE=1
    client_wg_down rlwg0 2>/dev/null || true
    api POST "/api/deleteConfiguration" "{\"Name\":\"${RL_CONFIG}\"}" >/dev/null 2>&1 || true
}
trap rl_cleanup EXIT

# url-encode a WireGuard public key for use in a query string.
rl_urlenc() { printf '%s' "$1" | sed 's/+/%2B/g; s|/|%2F|g; s/=/%3D/g'; }

ensure_session || exit 1
echo ""

# rl_ping_ok IP — ICMP IP over the tunnel using WireGate's own /api/ping/execute
# endpoint on the server, retrying briefly for the post-handshake settle.
# The minimal WireGate images deliberately omit iputils/ping (reduced attack
# surface), so we drive ICMP from the server via the dashboard's ping API
# (backed by icmplib) instead of a `ping` binary in the sidecar.  Pinging the
# client's tunnel IP sends ICMP echo over the shaped interface; the client
# kernel auto-replies, proving the tunnel carries traffic end to end.
# Success = is_alive true (or a non-zero received-packet count).
rl_ping_ok() {
    local ip="$1" i alive recv
    for i in 1 2 3 4 5 6; do
        api GET "/api/ping/execute?ipAddress=${ip}&count=2"
        if [ "$HTTP_STATUS" = "200" ]; then
            alive="$(json_field is_alive)"
            recv="$(json_field package_received)"
            if [ "$alive" = "true" ] || { [ -n "$recv" ] && [ "${recv%.*}" -gt 0 ] 2>/dev/null; }; then
                return 0
            fi
        fi
        sleep 2
    done
    return 1
}

# measure_throughput SCHEDULER — measure actual throughput via iperf3 and
# verify it is within ~15% of the configured download rate (RL_DOWNLOAD Kbps).
# Starts an iperf3 server inside the test-client sidecar, runs iperf3 client
# from the wiregate server container targeting the client's tunnel IP, parses
# the JSON output for the measured bits_per_second, converts to Kbps, and
# asserts it falls within ±15% of the expected cap.
measure_throughput() {
    local scheduler="$1"

    if ! container_exec "command -v iperf3 >/dev/null 2>&1"; then
        test_skip "iperf3 throughput measurement (${scheduler})" "iperf3 not found in server container"
        return 0
    fi

    # Retry loop: right after a qdisc swap (HTB → HFSC) the tunnel can take a
    # few seconds to settle, and a client racing the fresh iperf3 daemon never
    # establishes TCP — iperf3 then reports "connected":[] with no
    # bits_per_second.  Treat that as retryable rather than failing the suite.
    local attempt iperf_output measured_bps last_output=""
    for attempt in $(seq 1 6); do
        # Stop any lingering server from the previous attempt (iperf3 -1 only
        # exits after serving one client; with no client it stays up forever).
        client_exec "pkill iperf3" 2>/dev/null || true
        sleep 1

        # Start iperf3 server on the client sidecar, bound to the tunnel IP.
        # -B binds to the tunnel IP, -1 handles one client then exits, --daemon backgrounds.
        client_exec "iperf3 -s -B ${RL_CLIENT_IP} -p 5201 -1 --daemon" 2>/dev/null
        sleep 2

        # Run iperf3 client from the server container targeting the client's tunnel IP.
        # -t 5 runs for 5 seconds, -J outputs JSON for parsing.
        iperf_output=$(container_exec "iperf3 -c ${RL_CLIENT_IP} -t 5 -J" 2>/dev/null || true)
        last_output="$iperf_output"

        # Parse bits_per_second from end.sum_received in the JSON output.
        measured_bps=$(printf '%s' "$iperf_output" | grep -Eo '"bits_per_second"[[:space:]]*:[[:space:]]*[0-9.]+' | tail -1 | sed -E 's/.*:[[:space:]]*//')

        if [ -z "$measured_bps" ] || [ "$measured_bps" = "0" ] || [ "$measured_bps" = "0.0" ]; then
            [ "$attempt" -lt 6 ] && \
                echo "iperf3 measurement (${scheduler}) attempt ${attempt}: no throughput — retrying..."
            continue
        fi
        break
    done

    # Clean up any lingering iperf3 on the client sidecar.
    client_exec "pkill iperf3" 2>/dev/null || true

    if [ -z "$measured_bps" ] || [ "$measured_bps" = "0" ] || [ "$measured_bps" = "0.0" ]; then
        local ctx="${last_output:0:200}"
        test_fail "iperf3 throughput measurement (${scheduler})" "could not measure throughput after 6 attempts; output: ${ctx}"
        return 1
    fi

    # Convert bits_per_second to Kbps (iperf3 reports in bits/sec).
    local measured_kbps
    measured_kbps=$(awk "BEGIN {printf \"%.0f\", ${measured_bps} / 1000}")

    # Tolerance: ±15% of the configured download rate.
    local low high
    low=$(awk "BEGIN {printf \"%.0f\", ${RL_DOWNLOAD} * 0.85}")
    high=$(awk "BEGIN {printf \"%.0f\", ${RL_DOWNLOAD} * 1.15}")

    local label="iperf3 throughput ${measured_kbps} Kbps vs ${RL_DOWNLOAD} Kbps cap (${scheduler})"
    if [ "$measured_kbps" -ge "$low" ] && [ "$measured_kbps" -le "$high" ]; then
        test_pass "$label"
    else
        test_fail "$label" "measured ${measured_kbps} Kbps, expected ${RL_DOWNLOAD} Kbps +/-15% (${low}-${high} Kbps)"
    fi
}

# ── Preconditions: traffic-weir binary present in the live container ─────────
if ! check_container; then
    test_fail "Traffic-weir rate-limit suite" "live wiregate container not found"
    finish_suite "Traffic-Weir Rate-Limit (live)"
    exit $?
fi
if ! traffic_weir_available; then
    test_fail "Traffic-weir rate-limit suite" "traffic-weir binary absent in ${WIREGATE_CONTAINER}"
    finish_suite "Traffic-Weir Rate-Limit (live)"
    exit $?
fi
test_pass "traffic-weir binary present in ${WIREGATE_CONTAINER}"

# ── Pick a ListenPort not already used by an existing configuration ──────────
# The client sidecar shares the compose network with the server, so it can
# reach any UDP port directly — we are not limited to the host-published
# 4430-4433 range.  Query the live configs and choose the first free port.
api GET "/api/getConfigurations"
USED_PORTS="$(printf '%s' "$HTTP_BODY" | grep -oE '"ListenPort"[[:space:]]*:[[:space:]]*[0-9]+' | grep -oE '[0-9]+$')"
for candidate in $(seq 51820 51920); do
    if ! printf '%s\n' "$USED_PORTS" | grep -qx "$candidate"; then
        RL_PORT="$candidate"
        break
    fi
done
[ -z "$RL_PORT" ] && RL_PORT=51820
echo "Using free ListenPort ${RL_PORT} for ${RL_CONFIG}"

# ── Provision a config with a known server keypair ───────────────────────────
srv_priv="$(client_genkey)"
srv_pub="$(client_pubkey "$srv_priv")"
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${RL_CONFIG}\",\"Address\":\"${RL_SERVER_IP}/24\",\"ListenPort\":${RL_PORT},\"PrivateKey\":\"${srv_priv}\",\"PublicKey\":\"${srv_pub}\",\"Protocol\":\"wireguard\"}"
if ! assert_ok "Create shaping config ${RL_CONFIG}"; then
    finish_suite "Traffic-Weir Rate-Limit (live)"
    exit $?
fi

# ── Register the client sidecar's real key as the shaped peer ────────────────
# Register the peer BEFORE bringing the interface up so wg-quick loads it into
# the kernel immediately (adding a peer to an already-up interface only reaches
# the kernel on WireGate's periodic re-sync, which delays return routing).
peer_priv="$(client_genkey)"
PEER_KEY="$(client_pubkey "$peer_priv")"
api POST "/api/addPeers/${RL_CONFIG}" \
    "{\"public_key\":\"${PEER_KEY}\",\"allowed_ips\":[\"${RL_CLIENT_IP}/32\"],\"name\":\"rl-client\",\"keepalive\":25,\"mtu\":1420,\"DNS\":\"1.1.1.1\"}"
assert_ok "Register shaped client peer on ${RL_CONFIG}"

# Bring the server interface up (with the peer present) so tc has a real device
# to attach qdiscs to and the kernel knows the peer's route from the start.
api GET "/api/getWireguardConfigurationInfo?configurationName=${RL_CONFIG}"
if [ "$(json_field "Status")" != "true" ]; then
    api GET "/api/toggleConfiguration/?configurationName=${RL_CONFIG}"
fi
api GET "/api/getWireguardConfigurationInfo?configurationName=${RL_CONFIG}"
[ "$(json_field "Status")" = "true" ] \
    && test_pass "Server interface ${RL_CONFIG} is up" \
    || test_fail "Server interface ${RL_CONFIG} is up" "interface did not come up; $(_ctx)"

# ── set_rate_and_verify SCHEDULER — set a limit and verify API + kernel state ─
# Asserts the API round-trip AND the real tc qdisc/class state traffic-weir
# programmed.  The download class shows the configured rate verbatim (2Mbit).
# Callers must ensure no other limit is active on the interface first, since
# traffic-weir preserves an existing root qdisc while a peer is still shaped.
set_rate_and_verify() {
    local scheduler="$1"

    api POST "/api/set_peer_rate_limit" \
        "{\"interface\":\"${RL_CONFIG}\",\"peer_key\":\"${PEER_KEY}\",\"upload_rate\":${RL_UPLOAD},\"download_rate\":${RL_DOWNLOAD},\"scheduler_type\":\"${scheduler}\"}"
    if ! assert_ok "set_peer_rate_limit (${scheduler} ${RL_UPLOAD}/${RL_DOWNLOAD})"; then
        return 1
    fi

    # API read-back (rates come back as floats, e.g. 1000.0).
    api GET "/api/get_peer_rate_limit?interface=${RL_CONFIG}&peer_key=$(rl_urlenc "$PEER_KEY")"
    if assert_ok "get_peer_rate_limit reflects the ${scheduler} limit"; then
        local up down sched
        up="$(json_field upload_rate)"; down="$(json_field download_rate)"
        sched="$(json_field scheduler_type)"
        { [ "$up" = "${RL_UPLOAD}" ] || [ "$up" = "${RL_UPLOAD}.0" ]; } \
            && test_pass "upload_rate persisted (${scheduler})" \
            || test_fail "upload_rate persisted (${scheduler})" "expected ${RL_UPLOAD}, got '$up'"
        { [ "$down" = "${RL_DOWNLOAD}" ] || [ "$down" = "${RL_DOWNLOAD}.0" ]; } \
            && test_pass "download_rate persisted (${scheduler})" \
            || test_fail "download_rate persisted (${scheduler})" "expected ${RL_DOWNLOAD}, got '$down'"
        [ "$sched" = "${scheduler}" ] \
            && test_pass "scheduler_type persisted (${scheduler})" \
            || test_fail "scheduler_type persisted (${scheduler})" "expected ${scheduler}, got '$sched'"
    fi

    # Interface scheduler query should report this scheduler.
    api GET "/api/get_interface_scheduler?interface=${RL_CONFIG}"
    assert_ok "get_interface_scheduler reports ${scheduler}"

    # Real kernel state: the root qdisc traffic-weir installed.
    if container_exec "tc qdisc show dev ${RL_CONFIG} | grep -qiw ${scheduler}"; then
        test_pass "tc root qdisc is ${scheduler} on ${RL_CONFIG}"
    else
        test_fail "tc root qdisc is ${scheduler} on ${RL_CONFIG}" \
            "qdisc: $(container_exec "tc qdisc show dev ${RL_CONFIG}" 2>/dev/null || true)"
    fi

    # Real kernel state: the configured download rate (2Mbit) is present as a
    # shaping class — proof traffic-weir programmed the cap into the kernel.
    if container_exec "tc class show dev ${RL_CONFIG} | grep -q '2Mbit'"; then
        test_pass "tc class shows the 2Mbit download cap (${scheduler})"
    else
        test_fail "tc class shows the 2Mbit download cap (${scheduler})" \
            "classes: $(container_exec "tc class show dev ${RL_CONFIG}" 2>/dev/null || true)"
    fi
}

remove_limit() {
    api POST "/api/remove_peer_rate_limit" \
        "{\"interface\":\"${RL_CONFIG}\",\"peer_key\":\"${PEER_KEY}\"}"
}

# ── Establish the real tunnel FIRST ──────────────────────────────────────────
# Real-world order: the peer connects, then it gets shaped.  (Applying shaping
# before the peer's tunnel exists leaves the ingress police filter dropping the
# peer's traffic once it connects.)
TUNNEL_UP=0
if ! client_running; then
    test_fail "WireGuard client sidecar running" "${WG_TEST_CLIENT} is not running"
else
    test_pass "WireGuard client sidecar running"
    client_wg_down rlwg0
    rl_conf="[Interface]
PrivateKey = ${peer_priv}
Address = ${RL_CLIENT_IP}/32
MTU = 1420

[Peer]
PublicKey = ${srv_pub}
Endpoint = ${WIREGATE_CONTAINER}:${RL_PORT}
AllowedIPs = ${RL_SUBNET}.0/24
PersistentKeepalive = 25"

    if client_wg_up "$rl_conf" rlwg0 >/dev/null 2>&1; then
        test_pass "wg-quick up (tunnel to shaped interface)"
        handshake_ok=0
        for _ in 1 2 3 4; do
            sleep 2
            if client_handshake_ok rlwg0; then handshake_ok=1; break; fi
        done
        if [ "$handshake_ok" = "1" ]; then
            # A non-zero "received" count proves the server returned encrypted
            # traffic over the shaped interface (handshake response/keepalives),
            # i.e. the tunnel to the shaped interface is bidirectionally live.
            if client_wg_show rlwg0 | grep -qE 'transfer:.*received'; then
                test_pass "WireGuard handshake established (bidirectional)"
            else
                test_pass "WireGuard handshake established"
            fi
            TUNNEL_UP=1
        else
            test_fail "WireGuard handshake established" "no handshake: $(client_wg_show rlwg0)"
        fi

        # ICMP over the tunnel: the server pings the client's tunnel IP via the
        # dashboard ping API.  Traffic traverses the shaped interface and the
        # client kernel auto-replies, proving the data path end to end.
        if [ "$TUNNEL_UP" = "1" ]; then
            if rl_ping_ok "${RL_CLIENT_IP}"; then
                test_pass "ICMP over tunnel (server → client ${RL_CLIENT_IP})"
            else
                test_fail "ICMP over tunnel (server → client ${RL_CLIENT_IP})" "ping through the tunnel failed"
            fi
        fi
    else
        test_fail "wg-quick up (tunnel to shaped interface)" "tunnel did not come up in ${WG_TEST_CLIENT}"
    fi
fi

# ── HTB: shape the connected peer, verify the real kernel enforcement state ──
set_rate_and_verify htb
# ICMP must still flow through the shaped tunnel (small packets, well under cap).
if [ "$TUNNEL_UP" = "1" ]; then
    if rl_ping_ok "${RL_CLIENT_IP}"; then
        test_pass "ICMP over HTB-shaped tunnel (server → client)"
    else
        test_fail "ICMP over HTB-shaped tunnel (server → client)" "ping through the shaped tunnel failed"
    fi
fi
if [ "$TUNNEL_UP" = "1" ]; then
    measure_throughput htb
fi
remove_limit
assert_ok "remove_peer_rate_limit (htb)"

# ── HFSC: remove first so traffic-weir swaps the root qdisc, then verify ─────
set_rate_and_verify hfsc
# ICMP must still flow through the shaped tunnel (small packets, well under cap).
# Same settle gate HTB has — after the root qdisc swap the data path can take a
# moment to recover, and iperf3 (below) needs the tunnel live before it runs.
if [ "$TUNNEL_UP" = "1" ]; then
    if rl_ping_ok "${RL_CLIENT_IP}"; then
        test_pass "ICMP over HFSC-shaped tunnel (server → client)"
    else
        test_fail "ICMP over HFSC-shaped tunnel (server → client)" "ping through the shaped tunnel failed"
    fi
fi
if [ "$TUNNEL_UP" = "1" ]; then
    measure_throughput hfsc
fi

# ── Remove the rate limit and verify it is cleared ───────────────────────────
remove_limit
assert_ok "remove_peer_rate_limit (hfsc)"

api GET "/api/get_peer_rate_limit?interface=${RL_CONFIG}&peer_key=$(rl_urlenc "$PEER_KEY")"
up_after="$(json_field upload_rate)"; down_after="$(json_field download_rate)"
{ [ "$up_after" = "0" ] || [ "$up_after" = "0.0" ] || [ -z "$up_after" ]; } \
    && { [ "$down_after" = "0" ] || [ "$down_after" = "0.0" ] || [ -z "$down_after" ]; } \
    && test_pass "Rate limit cleared after removal" \
    || test_fail "Rate limit cleared after removal" "upload=$up_after down=$down_after"

client_wg_down rlwg0
rl_cleanup
finish_suite "Traffic-Weir Rate-Limit (live)"
exit $?
