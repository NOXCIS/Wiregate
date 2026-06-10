#!/bin/bash
# Tier 3 infrastructure-dependent API tests (jq-free, logged) — conditional.
#
# These hit endpoints needing external infrastructure (SMTP, Tor, traffic-weir,
# network egress) or that are expensive/destructive. Each group is opt-in via an
# env var. For endpoints whose verdict depends on whether the backing service is
# present, we use assert_well_formed (200 + valid status) to confirm the
# endpoint handled the request, rather than asserting the feature is configured.
#
#   RUN_EMAIL_TESTS=1   email send/previewBody (needs SMTP)
#   RUN_TOR_TESTS=1     Tor config/process/logs (needs Tor)
#   RUN_WEIR_TESTS=1    traffic-weir (needs the binary in-container)
#   RUN_NUKE_TESTS=1    nuke_interface (DESTRUCTIVE)
#   RUN_PING_TESTS=1    ping/traceroute (needs network egress + raw sockets)
#   RUN_POOL_TESTS=1    bulk thread/process pool endpoints (expensive)
#
#   SPOOF_INFRA=1       Provision spoofed infrastructure so the groups run for
#                       real instead of being skipped:
#                         • starts a stdlib SMTP sink and points WireGate at it,
#                           so /api/email/* complete real SMTP transactions;
#                         • creates a throwaway config + peer for the email
#                           preview/attachment paths;
#                         • enables the email, pool, ping, Tor and traffic-weir
#                           (nuke) groups when the binary is mounted in-container;
#                       (Tor process/logs endpoints respond without a live
#                       daemon, so they are asserted well-formed, not "running".)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "infra"

echo "=========================================="
echo "Tier 3: Infrastructure-Dependent API Tests"
echo "=========================================="

SPOOF_INFRA="${SPOOF_INFRA:-0}"
SPOOF_CONFIG=""
SPOOF_PEER=""
SPOOF_RECEIVER="sink@wiregate.local"

spoof_teardown() {
    [ -n "$SPOOF_CONFIG" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${SPOOF_CONFIG}\"}" >/dev/null 2>&1
    smtp_sink_down
}

if [ "$SPOOF_INFRA" = "1" ]; then
    echo "SPOOF_INFRA=1 — provisioning spoofed infrastructure"
else
    echo "Skipped by default; set RUN_*_TESTS=1, or SPOOF_INFRA=1 to provision."
fi
echo ""

ensure_session || exit 1
echo ""

# ── Spoof provisioning ───────────────────────────────────────────────────────
if [ "$SPOOF_INFRA" = "1" ]; then
    trap spoof_teardown EXIT

    # SMTP sink + WireGate email settings pointing at it.
    if smtp_sink_up; then
        for kv in \
            "server:${WG_TEST_SMTP}" \
            "port:${WG_TEST_SMTP_PORT}" \
            "encryption:NONE" \
            "username:testuser" \
            "email_password:testpass" \
            "send_from:wiregate@wiregate.local"; do
            api POST "/api/updateDashboardConfigurationItem" \
                "{\"section\":\"Email\",\"key\":\"${kv%%:*}\",\"value\":\"${kv#*:}\"}" >/dev/null
        done
        RUN_EMAIL_TESTS=1
    else
        echo "SMTP sink unavailable — email group will skip" >&2
    fi

    # Throwaway config + peer for the email preview/attachment paths.
    SPOOF_CONFIG="TF_$(date +%s | cut -c6-)"
    random_octet=$(( $(date +%s) % 255 ))
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${SPOOF_CONFIG}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(( 53600 + RANDOM % 300 )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}" >/dev/null
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        sleep 1
        api POST "/api/addPeers/${SPOOF_CONFIG}" \
            '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
        sleep 1
        api GET "/api/getWireguardConfigurationInfo?configurationName=${SPOOF_CONFIG}"
        SPOOF_PEER=$(json_field_last "id")
    else
        SPOOF_CONFIG=""
    fi

    RUN_POOL_TESTS=1
    RUN_PING_TESTS=1
    RUN_TOR_TESTS=1

    # traffic-weir is mounted by the hermetic runner; nuke the throwaway config.
    if check_container && container_exec "[ -x /WireGate/traffic-weir ]"; then
        RUN_WEIR_TESTS=1
        RUN_NUKE_TESTS=1
    fi
fi

api GET "/api/getConfigurations"
test_config_name=$(first_config_name)

# ── Email ────────────────────────────────────────────────────────────────────
if [ "${RUN_EMAIL_TESTS:-0}" = "1" ]; then
    echo "--- Email API Tests ---"

    # Plain send (no attachment).
    api POST "/api/email/send" \
        "{\"Receiver\":\"${SPOOF_RECEIVER}\",\"Subject\":\"WireGate Test Email\",\"Body\":\"Test from suite.\"}"
    if [ "$SPOOF_INFRA" = "1" ]; then
        assert_ok "Email send (via SMTP sink)"
    else
        assert_well_formed "Email send"
    fi

    # Attachment + template render through a real peer (spoof only).
    if [ "$SPOOF_INFRA" = "1" ] && [ -n "$SPOOF_PEER" ]; then
        api POST "/api/email/send" \
            "{\"Receiver\":\"${SPOOF_RECEIVER}\",\"Subject\":\"With attachment\",\"Body\":\"Peer {{peer.id}}\",\"ConfigurationName\":\"${SPOOF_CONFIG}\",\"Peer\":\"${SPOOF_PEER}\",\"IncludeAttachment\":true}"
        assert_ok "Email send with peer attachment (via SMTP sink)"

        api POST "/api/email/previewBody" \
            "{\"Body\":\"Hello, peer {{peer.id}}\",\"ConfigurationName\":\"${SPOOF_CONFIG}\",\"Peer\":\"${SPOOF_PEER}\"}"
        if assert_ok "Email preview body"; then
            assert_field_present "Email preview returns rendered data" "data"
        fi
    else
        # Without a peer, previewBody legitimately reports "specify config/peer".
        api POST "/api/email/previewBody" '{"Body":"Hello {{username}}, this is a test."}'
        assert_well_formed "Email preview body"
    fi
else
    test_skip "Email send" "RUN_EMAIL_TESTS not set"
    test_skip "Email preview body" "RUN_EMAIL_TESTS not set"
fi

# ── Tor ──────────────────────────────────────────────────────────────────────
if [ "${RUN_TOR_TESTS:-0}" = "1" ]; then
    echo "--- Tor API Tests ---"
    # Payloads match the real request models: TorConfigUpdate{type,content},
    # TorPluginUpdate{plugin in obfs4/webtunnel/snowflake, configType, useBridges},
    # TorProcessControl{action in start/stop, configType in main/dns},
    # TorBridgeRefresh / TorLogClear{configType, ...}.
    api POST "/api/tor/config/update" '{"type":"main","content":"# Test torrc\nSocksPort 9050\n"}'
    assert_well_formed "Tor config update"
    api POST "/api/tor/plugin/update" '{"plugin":"obfs4","configType":"main","useBridges":false}'
    assert_well_formed "Tor plugin update"
    api POST "/api/tor/bridges/refresh" '{"plugin":"obfs4","configType":"main"}'
    assert_well_formed "Tor bridges refresh"
    api POST "/api/tor/process/control" '{"action":"stop","configType":"main"}'
    assert_well_formed "Tor process control"
    api POST "/api/tor/logs/clear" '{"configType":"main","file":"notice.log"}'
    assert_well_formed "Tor logs clear"
else
    for t in "Tor config update" "Tor plugin update" "Tor bridges refresh" \
             "Tor process control" "Tor logs clear"; do
        test_skip "$t" "RUN_TOR_TESTS not set"
    done
fi

# ── Traffic Weir (DESTRUCTIVE nuke) ──────────────────────────────────────────
if [ "${RUN_WEIR_TESTS:-0}" = "1" ]; then
    echo "--- Traffic Weir API Tests ---"
    weir_available=0
    if check_container && container_exec "[ -x /WireGate/traffic-weir ]"; then
        weir_available=1
    fi
    nuke_cfg="${SPOOF_CONFIG:-$test_config_name}"
    if [ "$weir_available" = "1" ] && [ -n "$nuke_cfg" ]; then
        if [ "${RUN_NUKE_TESTS:-0}" = "1" ]; then
            api POST "/api/nuke_interface" "{\"interface\":\"${nuke_cfg}\"}"
            assert_well_formed "Nuke interface (DESTRUCTIVE)"
        else
            test_skip "Nuke interface" "RUN_NUKE_TESTS not set (destructive)"
        fi
    else
        test_skip "Traffic weir tests" "traffic-weir binary absent or no configuration"
    fi
else
    test_skip "Nuke interface" "RUN_WEIR_TESTS not set"
fi

# ── Ping / Traceroute ────────────────────────────────────────────────────────
if [ "${RUN_PING_TESTS:-0}" = "1" ]; then
    echo "--- Network Tool API Tests ---"
    api GET "/api/ping/execute?ipAddress=127.0.0.1&count=1"
    assert_well_formed "Ping execute"

    api GET "/api/ping/execute"
    assert_http "Ping execute (missing params rejected)" "422"

    api GET "/api/traceroute/execute?ipAddress=127.0.0.1"
    assert_well_formed "Traceroute execute"
else
    for t in "Ping execute" "Ping execute (missing params rejected)" "Traceroute execute"; do
        test_skip "$t" "RUN_PING_TESTS not set"
    done
fi

# ── Pool performance ─────────────────────────────────────────────────────────
pool_endpoints=(
    "threadPool/bulkPeerStatus" "threadPool/bulkRedisOps"
    "threadPool/bulkFileOps" "threadPool/bulkWgCommands"
    "processPool/bulkPeerProcessing" "processPool/bulkPeerValidation"
    "processPool/bulkPeerEncryption" "processPool/bulkUsageAnalysis"
    "processPool/bulkQrGeneration" "processPool/performanceTest"
)
if [ "${RUN_POOL_TESTS:-0}" = "1" ]; then
    echo "--- Pool Performance API Tests ---"
    for ep in "${pool_endpoints[@]}"; do
        api POST "/api/${ep}" '{}'
        assert_well_formed "POST /${ep}"
    done
else
    for ep in "${pool_endpoints[@]}"; do
        test_skip "POST /${ep}" "RUN_POOL_TESTS not set"
    done
fi

finish_suite "Tier 3 Infrastructure-Dependent API"
exit $?
