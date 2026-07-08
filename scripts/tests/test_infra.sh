#!/bin/bash
# Tier 3 infrastructure-dependent API tests (jq-free, logged) — conditional.
#
# These hit endpoints needing external infrastructure (SMTP, LDAP, Tor,
# traffic-weir, network egress) or that are expensive/destructive. Each group is
# opt-in via an env var. For endpoints whose verdict depends on whether the
# backing service is present, we use assert_well_formed (200 + valid status) to
# confirm the endpoint handled the request, rather than asserting the feature is
# configured.
#
#   RUN_EMAIL_TESTS=1   email send/previewBody (needs SMTP)
#   RUN_LDAP_TESTS=1    LDAP connection/settings/login (needs OpenLDAP)
#   RUN_TOR_TESTS=1     Tor config/process/logs (needs Tor)
#   RUN_WEIR_TESTS=1    traffic-weir (needs the binary in-container)
#   RUN_NUKE_TESTS=1    nuke_interface (DESTRUCTIVE)
#   RUN_PING_TESTS=1    ping/traceroute (needs network egress + raw sockets)
#   RUN_POOL_TESTS=1    bulk thread/process pool endpoints (expensive)
#
#   TEST_INFRA=1        Run the groups against the real infrastructure sidecars
#                       (Mailpit + OpenLDAP) provided by docker-compose.test.yml:
#                         • points WireGate's Email/* settings at Mailpit, so
#                           /api/email/* complete real SMTP transactions, and
#                           verifies the message landed in the Mailpit inbox;
#                         • exercises /api/testLDAPConnection, the LDAP settings
#                           round-trip and a real LDAP login through
#                           /api/authenticate against OpenLDAP;
#                         • creates a throwaway config + peer for the email
#                           preview/attachment paths;
#                         • enables the pool, ping, Tor and traffic-weir (nuke)
#                           groups when the binary is mounted in-container.
#                       (Tor process/logs endpoints respond without a live
#                       daemon, so they are asserted well-formed, not "running".)
#                       SPOOF_INFRA is honoured as a deprecated alias.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "infra"

echo "=========================================="
echo "Tier 3: Infrastructure-Dependent API Tests"
echo "=========================================="

TEST_INFRA="${TEST_INFRA:-${SPOOF_INFRA:-1}}"
INFRA_CONFIG=""
INFRA_PEER=""
INFRA_RECEIVER="wiregateuser@wiregate.local"
MAILPIT_OK=0
LDAP_OK=0

infra_teardown() {
    [ -n "$INFRA_CONFIG" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${INFRA_CONFIG}\"}" >/dev/null 2>&1
}

# container_running NAME — true if a container with that exact name is running.
container_running() {
    docker ps --format '{{.Names}}' 2>/dev/null | grep -q "^$1$"
}

# ldap_settings_json ENABLED — full LDAP settings payload pointed at the sidecar.
# search_filter is stored through configparser (BasicInterpolation), so the
# literal percent must be doubled as "%%s" — exactly like the shipped default
# "(sAMAccountName=%%s)".  It is read back as "(uid=%s)" and interpolated with
# the username at login.  In printf, "%%%%s" emits the JSON literal "%%s".
ldap_settings_json() {
    local enabled="$1"
    printf '{"enabled":%s,"server":"%s","port":%s,"use_ssl":false,"bind_dn":"%s","bind_password":"%s","search_base":"%s","search_filter":"(uid=%%%%s)","attr_username":"uid","require_group":false,"group_dn":"","domain":"%s"}' \
        "$enabled" "$WG_TEST_LDAP" "$WG_LDAP_PORT" "$WG_LDAP_ADMIN_DN" "$WG_LDAP_ADMIN_PW" "$WG_LDAP_USERS_OU" "$WG_LDAP_DOMAIN"
}

if [ "$TEST_INFRA" = "1" ]; then
    echo "TEST_INFRA=1 — running against the real infrastructure sidecars"
else
    echo "Skipped by default; set RUN_*_TESTS=1, or TEST_INFRA=1 to run against sidecars."
fi
echo ""

ensure_session || exit 1
echo ""

# ── Infra provisioning ───────────────────────────────────────────────────────
if [ "$TEST_INFRA" = "1" ]; then
    trap infra_teardown EXIT

    # Mailpit (real SMTP): point WireGate's email settings at it.
    if container_running "$WG_TEST_MAILPIT"; then
        MAILPIT_OK=1
        for kv in \
            "server:${WG_TEST_MAILPIT}" \
            "port:${WG_TEST_SMTP_PORT}" \
            "encryption:NONE" \
            "username:testuser" \
            "email_password:testpass" \
            "send_from:wiregate@wiregate.local"; do
            api POST "/api/updateDashboardConfigurationItem" \
                "{\"section\":\"Email\",\"key\":\"${kv%%:*}\",\"value\":\"${kv#*:}\"}" >/dev/null
        done
        RUN_EMAIL_TESTS=1
    elif [ -n "${CI:-}" ]; then
        # In CI the Mailpit sidecar is always started by compose (it is not
        # profile-gated).  If it is missing the real SMTP path would silently
        # downgrade to assert_well_formed — fail loudly instead of going green.
        test_fail "Mailpit sidecar running (CI)" \
            "container ${WG_TEST_MAILPIT} not running with TEST_INFRA=1 — email tests would silently skip real delivery"
    else
        echo "Mailpit not running — email group will skip" >&2
    fi

    # OpenLDAP: enable the LDAP group.
    if container_running "$WG_TEST_LDAP"; then
        LDAP_OK=1
        RUN_LDAP_TESTS=1
    elif [ -n "${CI:-}" ]; then
        # Same guard for the OpenLDAP sidecar: it is always brought up in CI, so
        # a missing container means the whole LDAP group would silently skip.
        test_fail "OpenLDAP sidecar running (CI)" \
            "container ${WG_TEST_LDAP} not running with TEST_INFRA=1 — LDAP tests would silently skip"
    else
        echo "OpenLDAP not running — LDAP group will skip" >&2
    fi

    # Throwaway config + peer for the email preview/attachment paths.
    INFRA_CONFIG="TF_$(date +%s | cut -c6-)"
    random_octet=$(test_random_subnet_octet)
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${INFRA_CONFIG}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(( 53600 + RANDOM % 300 )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}" >/dev/null
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        sleep 1
        api POST "/api/addPeers/${INFRA_CONFIG}" \
            '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
        sleep 1
        api GET "/api/getWireguardConfigurationInfo?configurationName=${INFRA_CONFIG}"
        INFRA_PEER=$(json_field_last "id")
    else
        INFRA_CONFIG=""
    fi

    RUN_POOL_TESTS=1
    RUN_PING_TESTS=1
    RUN_TOR_TESTS=1

    # traffic-weir ships in the live image; nuke the throwaway config.
    if traffic_weir_available; then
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
        "{\"Receiver\":\"${INFRA_RECEIVER}\",\"Subject\":\"WireGate Test Email\",\"Body\":\"Test from suite.\"}"
    if [ "$MAILPIT_OK" = "1" ]; then
        if assert_ok "Email send (via Mailpit)"; then
            sleep 1
            if mailpit_messages_contain "WireGate Test Email"; then
                test_pass "Email delivered to Mailpit inbox"
            else
                test_fail "Email delivered to Mailpit inbox" "subject not found in Mailpit messages"
            fi
        fi
    else
        assert_well_formed "Email send"
    fi

    # Attachment + template render through a real peer.
    if [ "$MAILPIT_OK" = "1" ] && [ -n "$INFRA_PEER" ]; then
        api POST "/api/email/send" \
            "{\"Receiver\":\"${INFRA_RECEIVER}\",\"Subject\":\"With attachment\",\"Body\":\"Peer {{peer.id}}\",\"ConfigurationName\":\"${INFRA_CONFIG}\",\"Peer\":\"${INFRA_PEER}\",\"IncludeAttachment\":true}"
        if assert_ok "Email send with peer attachment (via Mailpit)"; then
            sleep 1
            if mailpit_messages_contain "With attachment"; then
                test_pass "Attachment email delivered to Mailpit inbox"
            else
                test_fail "Attachment email delivered to Mailpit inbox" "subject not found in Mailpit messages"
            fi
        fi

        api POST "/api/email/previewBody" \
            "{\"Body\":\"Hello, peer {{peer.id}}\",\"ConfigurationName\":\"${INFRA_CONFIG}\",\"Peer\":\"${INFRA_PEER}\"}"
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

# ── LDAP ─────────────────────────────────────────────────────────────────────
if [ "${RUN_LDAP_TESTS:-0}" = "1" ]; then
    echo "--- LDAP API Tests ---"

    # Connection test against the seeded OpenLDAP (admin bind + base search).
    api POST "/api/testLDAPConnection" \
        "{\"server\":\"${WG_TEST_LDAP}\",\"port\":${WG_LDAP_PORT},\"use_ssl\":false,\"bind_dn\":\"${WG_LDAP_ADMIN_DN}\",\"bind_password\":\"${WG_LDAP_ADMIN_PW}\",\"search_base\":\"${WG_LDAP_USERS_OU}\"}"
    assert_ok "Test LDAP connection"

    # Settings round-trip (disabled, so login flow stays under our control).
    api POST "/api/saveLDAPSettings" "$(ldap_settings_json false)"
    assert_ok "Save LDAP settings"

    api GET "/api/getLDAPSettings"
    if assert_ok "Get LDAP settings"; then
        assert_field_present "LDAP settings include bind_dn" "bind_dn"
        refute_body_contains "LDAP settings do not leak bind_password" "bind_password"
    fi

    # Real LDAP login through /api/authenticate, in an isolated throwaway
    # session so the shared admin session is never disturbed.  Enabling LDAP
    # routes all NEW logins through OpenLDAP (auth_api.py), so we restore
    # enabled=false immediately afterwards.
    api POST "/api/saveLDAPSettings" "$(ldap_settings_json true)"
    if assert_ok "Enable LDAP authentication"; then
        ORIG_COOKIE="$COOKIE_FILE"; ORIG_CSRF="$CSRF_TOKEN_FILE"
        COOKIE_FILE="/tmp/wiregate_ldap_login_cookies.txt"
        CSRF_TOKEN_FILE="/tmp/wiregate_ldap_login_csrf.txt"
        rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"

        api POST "/api/authenticate" \
            "{\"username\":\"${WG_LDAP_TEST_USER}\",\"password\":\"${WG_LDAP_TEST_PW}\"}"
        if assert_ok "LDAP user login"; then
            api GET "/api/validateAuthentication"
            assert_field_eq "LDAP session validates (data=true)" "data" "true"
        fi

        rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
        COOKIE_FILE="$ORIG_COOKIE"; CSRF_TOKEN_FILE="$ORIG_CSRF"
    fi

    # Restore: disable LDAP so the rest of the run authenticates locally.
    api POST "/api/saveLDAPSettings" "$(ldap_settings_json false)"
    assert_ok "Disable LDAP authentication (restore)"
else
    for t in "Test LDAP connection" "Save LDAP settings" "Get LDAP settings" \
             "Enable LDAP authentication" "LDAP user login" "Disable LDAP authentication (restore)"; do
        test_skip "$t" "RUN_LDAP_TESTS not set"
    done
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
    nuke_cfg="${INFRA_CONFIG:-$test_config_name}"
    if [ -n "$nuke_cfg" ]; then
        if ! traffic_weir_available; then
            test_fail "Nuke interface (DESTRUCTIVE)" "traffic-weir binary absent in ${WIREGATE_CONTAINER}"
        elif [ "${RUN_NUKE_TESTS:-0}" = "1" ]; then
            api POST "/api/nuke_interface" "{\"interface\":\"${nuke_cfg}\"}"
            assert_well_formed "Nuke interface (DESTRUCTIVE)"
        else
            test_skip "Nuke interface" "RUN_NUKE_TESTS not set (destructive)"
        fi
    else
        test_fail "Nuke interface (DESTRUCTIVE)" "no configuration available for traffic-weir nuke test"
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
