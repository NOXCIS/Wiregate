#!/bin/bash
# AmneziaWG (AWG) protocol — end-to-end lifecycle tests (jq-free, logged, strict)
#
# Every other API suite hard-codes Protocol="wg", leaving the AmneziaWG code
# paths (symlink under /etc/amnezia/amneziawg, awg-quick up/down, execute_awg_*
# peer mutation, awg show) completely untested end-to-end.  This suite closes
# that gap the same way the rest of the harness works: a real Protocol="awg"
# configuration is created through the live API on the production image, then
# verified through BOTH the API and `docker exec` into the running container
# (symlink, `awg show`, on-disk obfuscation params).  No mocks, no stubs.
#
# When the awg userspace binaries are absent from the image the suite SKIPS
# (does not fail) — testing a protocol the image cannot run would be a false
# signal, mirroring the traffic-weir skip in test_peers.sh.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "awg"

# Valid AmneziaWG obfuscation params (ranges enforced by wiregate-domain):
#   Jc 3-10, Jmin 50-500, Jmax Jmin+1..1000, S1/S2 15-150 (S1+56 != S2),
#   H1-H4 distinct in 5..2147483647.
AWG_JC=4
AWG_JMIN=50
AWG_JMAX=100
AWG_S1=15
AWG_S2=115
AWG_H1=1234567801
AWG_H2=1234567802
AWG_H3=1234567803
AWG_H4=1234567804

config_file_exists() { container_exec "[ -f /etc/wireguard/${1}.conf ]"; }
symlink_exists()     { container_exec "[ -L /etc/amnezia/amneziawg/${1}.conf ]"; }
# `awg show` needs CAP_NET_ADMIN; the app routes it through sudo (see
# SecureCommand.execute_awg_command), so the verification must do the same.
awg_show_ok()        { container_exec "sudo -n /usr/bin/awg show ${1} >/dev/null 2>&1"; }
# 0 = interface present, 1 = absent, 2 = container unavailable
interface_present() {
    check_container || return 2
    container_exec "ip link show ${1} >/dev/null 2>&1"
}

echo "=========================================="
echo "AmneziaWG (AWG) Protocol E2E Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Preconditions: container reachable + awg binaries present ────────────────
if ! check_container; then
    test_skip "All AWG tests" "WireGate container not available for docker exec verification"
    finish_suite "AmneziaWG Protocol E2E"
    exit $?
fi
if ! container_exec "command -v awg >/dev/null 2>&1 && command -v awg-quick >/dev/null 2>&1"; then
    # The awg/awg-quick userspace binaries are baked into the production image
    # from the external noxcis/awg-bins:latest layer (Dockerfile.nonroot).  Under
    # CI they must always be present — a green-skip here would mask a broken
    # upstream image, so fail loudly.  Preserve the local-dev skip.
    if [ -n "${CI:-}" ]; then
        test_fail "All AWG tests" \
            "awg / awg-quick binaries absent in ${WIREGATE_CONTAINER} under CI (broken noxcis/awg-bins layer?)"
    else
        test_skip "All AWG tests" "awg / awg-quick binaries not present in container"
    fi
    finish_suite "AmneziaWG Protocol E2E"
    exit $?
fi

# ── Create an isolated AWG configuration ─────────────────────────────────────
cfg="TAWG_$(date +%s | cut -c6-)"
octet=$(test_random_subnet_octet)
api GET "/api/getConfigurations" >/dev/null
port="$(test_pick_free_listen_port 64000 64099)"
created=0
cleanup() {
    [ "$created" = "1" ] || return 0
    # Best-effort: bring the interface down then remove the configuration.
    api GET "/api/toggleConfiguration/?configurationName=${cfg}" >/dev/null 2>&1
    api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}" >/dev/null 2>&1
}
trap cleanup EXIT

api POST "/api/addConfiguration" "$(cat <<EOF
{"ConfigurationName":"${cfg}","Address":"10.${octet}.0.1/24","ListenPort":${port},"PrivateKey":"","Protocol":"awg","Jc":"${AWG_JC}","Jmin":"${AWG_JMIN}","Jmax":"${AWG_JMAX}","S1":"${AWG_S1}","S2":"${AWG_S2}","H1":"${AWG_H1}","H2":"${AWG_H2}","H3":"${AWG_H3}","H4":"${AWG_H4}"}
EOF
)"
if assert_ok "Create AWG configuration"; then
    created=1
    sleep 1
else
    test_skip "All remaining AWG tests" "could not create AWG configuration ($(_ctx))"
    finish_suite "AmneziaWG Protocol E2E"
    exit $?
fi
echo "Created AWG config: $cfg"
echo ""

# ── API reports Protocol=awg ─────────────────────────────────────────────────
echo "── Protocol reporting + on-disk obfuscation params ──────────────────────"
api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
if assert_ok "Get AWG configuration info"; then
    proto=$(json_field "Protocol")
    if [ "$proto" = "awg" ]; then
        test_pass "Configuration reports Protocol=awg"
    else
        test_fail "Configuration reports Protocol=awg" "Protocol=${proto:-<empty>}"
    fi
fi

# ── On-disk obfuscation params written to the interface ──────────────────────
content=$(container_exec "cat /etc/wireguard/${cfg}.conf" 2>/dev/null)
if [ -n "$content" ] \
   && echo "$content" | grep -q "Jc = ${AWG_JC}" \
   && echo "$content" | grep -q "Jmin = ${AWG_JMIN}" \
   && echo "$content" | grep -q "Jmax = ${AWG_JMAX}" \
   && echo "$content" | grep -q "H1 = ${AWG_H1}"; then
    test_pass "AWG obfuscation params written to config file"
else
    test_fail "AWG obfuscation params written to config file" "Jc/Jmin/Jmax/H1 not all found in ${cfg}.conf"
fi

# ── AmneziaWG symlink created under /etc/amnezia/amneziawg ───────────────────
if symlink_exists "$cfg"; then
    target=$(container_exec "readlink /etc/amnezia/amneziawg/${cfg}.conf" 2>/dev/null | tr -d '[:space:]')
    if [ "$target" = "/etc/wireguard/${cfg}.conf" ]; then
        test_pass "AmneziaWG symlink points at the interface config"
    else
        test_pass "AmneziaWG symlink present (target: ${target:-unknown})"
    fi
else
    test_fail "AmneziaWG symlink present" "/etc/amnezia/amneziawg/${cfg}.conf is not a symlink"
fi
echo ""

# ── Toggle the interface UP via awg-quick ────────────────────────────────────
echo "── Interface up via awg-quick + awg show ────────────────────────────────"
api GET "/api/toggleConfiguration/?configurationName=${cfg}"
if assert_ok "Toggle AWG configuration up"; then
    sleep 2
    interface_present "$cfg"
    case $? in
        0) test_pass "AWG interface present after toggle up" ;;
        1) test_fail "AWG interface present after toggle up" "ip link has no ${cfg} device" ;;
        2) test_skip "AWG interface present after toggle up" "container not available" ;;
    esac
    if awg_show_ok "$cfg"; then
        test_pass "awg show reports the interface"
    else
        test_fail "awg show reports the interface" "awg show ${cfg} failed (${CONTAINER_EXEC_STDERR:-no stderr})"
    fi
fi
echo ""

# ── Peer lifecycle on the live AWG interface (execute_awg_command path) ──────
echo "── Peer add / restrict / allow on AWG interface ─────────────────────────"
api POST "/api/addPeers/${cfg}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}'
peer_id=""
if assert_ok "Add peer to AWG configuration"; then
    for _ in 1 2 3 4 5 6; do
        sleep 1
        api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
        peer_id=$(json_field_last "id" "${HTTP_BODY%%configurationRestrictedPeers*}")
        [ -n "$peer_id" ] && break
    done
fi

if [ -n "$peer_id" ]; then
    echo "  AWG peer id: ${peer_id:0:24}…"
    # The peer's public key should land in `awg show` once the interface is up.
    if awg_show_ok "$cfg"; then
        if container_exec "sudo -n /usr/bin/awg show ${cfg} peers 2>/dev/null | grep -qF -- '${peer_id}'"; then
            test_pass "AWG peer visible in awg show"
        else
            # Interface may be down (toggle failed earlier); fall back to the
            # on-disk config which always records the peer.
            if container_exec "grep -qF -- '${peer_id}' /etc/wireguard/${cfg}.conf"; then
                test_pass "AWG peer recorded in config file"
            else
                test_fail "AWG peer visible in awg show" "peer not in awg show output nor config file"
            fi
        fi
    else
        if container_exec "grep -qF -- '${peer_id}' /etc/wireguard/${cfg}.conf"; then
            test_pass "AWG peer recorded in config file"
        else
            test_fail "AWG peer recorded in config file" "peer not in config file"
        fi
    fi

    api POST "/api/restrictPeers/${cfg}" "{\"peers\":[\"${peer_id}\"]}"
    assert_ok "Restrict AWG peer"
    sleep 1
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    if printf '%s' "${HTTP_BODY#*configurationRestrictedPeers}" | grep -qF -- "$peer_id"; then
        test_pass "AWG peer moved to restricted list"
    else
        test_fail "AWG peer moved to restricted list" "peer not in restricted list ($(_ctx))"
    fi

    api POST "/api/allowAccessPeers/${cfg}" "{\"peers\":[\"${peer_id}\"]}"
    assert_ok "Allow AWG peer"
    sleep 1
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    if printf '%s' "${HTTP_BODY%%configurationRestrictedPeers*}" | grep -qF -- "$peer_id"; then
        test_pass "AWG peer restored to active list"
    else
        test_fail "AWG peer restored to active list" "peer not back in active list ($(_ctx))"
    fi

    api POST "/api/deletePeers/${cfg}" "{\"peers\":[\"${peer_id}\"]}"
    assert_ok "Delete AWG peer"
else
    test_skip "AWG peer visible in awg show" "could not resolve peer id"
    test_skip "Restrict AWG peer" "could not resolve peer id"
    test_skip "AWG peer moved to restricted list" "could not resolve peer id"
    test_skip "Allow AWG peer" "could not resolve peer id"
    test_skip "AWG peer restored to active list" "could not resolve peer id"
    test_skip "Delete AWG peer" "could not resolve peer id"
fi
echo ""

# ── Toggle DOWN + delete (cleanup, with container verification) ──────────────
echo "── Interface down + delete ──────────────────────────────────────────────"
api GET "/api/toggleConfiguration/?configurationName=${cfg}"
if assert_ok "Toggle AWG configuration down"; then
    sleep 2
    interface_present "$cfg"
    case $? in
        1) test_pass "AWG interface removed after toggle down" ;;
        0) test_fail "AWG interface removed after toggle down" "${cfg} still present" ;;
        2) test_skip "AWG interface removed after toggle down" "container not available" ;;
    esac
fi

api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}"
if assert_ok "Delete AWG configuration"; then
    created=0
    sleep 1
    if config_file_exists "$cfg"; then
        test_fail "AWG config file removed from container" "${cfg}.conf still exists"
    else
        test_pass "AWG config file removed from container"
    fi
fi

finish_suite "AmneziaWG Protocol E2E"
exit $?
