#!/bin/bash
# Observability / introspection read-endpoint tests (jq-free, logged, strict)
#
# Closes the read-only API coverage gap catalogued in the test-gaps audit: the
# metrics/*, database read, rate-limit introspection, locale, theme, pool
# status, Tor read, CPS adaptation read, realtime-traffic, raw-file, backup
# inventory, sharePeer/get and ping-IP endpoints that no other suite touched.
#
# Same model as every other suite: real requests through curl against the LIVE
# compose stack, asserting the actual response (status + data shape), with an
# isolated config/peer/share created and torn down here.  No mocks, no stubs.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "observability"

# URL-encode (share/peer ids contain /, +, =).
urlencode() {
    printf '%s' "$1" | python3 -c "import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.read()), end='')" 2>/dev/null || printf '%s' "$1"
}

echo "=========================================="
echo "Observability / Introspection API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Isolated config + peer + share (for the config-scoped reads) ─────────────
test_config_name="TO_$(date +%s | cut -c6-)"
random_octet=$(( $(date +%s) % 250 + 1 ))
created_config=0
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(( 53600 + (RANDOM % 700) )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    created_config=1
    sleep 1
    echo "Created isolated config: $test_config_name"
else
    echo "Warning: could not create isolated config; config-scoped reads will skip ($(_ctx))"
fi
cleanup() {
    [ "$created_config" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null 2>&1
}
trap cleanup EXIT
echo ""

# =============================================================================
# Metrics / observability — metrics_api.py
# =============================================================================
echo "── System metrics ───────────────────────────────────────────────────────"
api GET "/api/metrics"
if assert_ok "Get system metrics"; then
    assert_field_present "System metrics include data" "data"
    assert_field_present "System metrics report time window" "time_window_seconds"
fi

api GET "/api/metrics/tasks"
if assert_ok "Get task metrics"; then
    assert_field_present "Task metrics include tasks key" "tasks"
fi

api GET "/api/metrics/database"
if assert_ok "Get database metrics"; then
    assert_field_present "Database metrics include database key" "database"
fi

api POST "/api/metrics/cleanup" "{}"
if assert_ok "Cleanup old metrics"; then
    assert_field_present "Metrics cleanup reports cleaned_count" "cleaned_count"
fi
echo ""

# =============================================================================
# Database — database_api.py (config/stats are read paths; test/clear-cache
# exercise the real DatabaseAPI helpers and may decline on SQLite/simple mode)
# =============================================================================
echo "── Database introspection ───────────────────────────────────────────────"
api GET "/api/database/config"
if assert_ok "Get database config"; then
    assert_field_present "Database config includes data" "data"
fi

api GET "/api/database/stats"
if assert_ok "Get database stats"; then
    assert_field_present "Database stats include data" "data"
fi

# test_connections runs the real connectivity probe; a non-active backend
# legitimately returns status=false, so assert it handled the request cleanly.
api POST "/api/database/test" '{"db_type":"sqlite"}'
if assert_well_formed "Test database connections"; then
    refute_body_contains "Database test has no traceback" "Traceback"
fi

api POST "/api/database/clear-cache" "{}"
if assert_well_formed "Clear database cache"; then
    refute_body_contains "Clear cache has no traceback" "Traceback"
fi
echo ""

# =============================================================================
# Auth / rate-limit introspection — auth_api.py
# =============================================================================
echo "── Rate-limit + auth introspection ──────────────────────────────────────"
api GET "/api/isTotpEnabled"
if assert_ok "Is TOTP enabled"; then
    assert_field_present "isTotpEnabled includes data" "data"
fi

# validate-csrf reads the token from the request BODY (the header path is the
# middleware's job); feed it the session's real token and expect acceptance.
csrf_tok=$(get_csrf_token)
if [ -n "$csrf_tok" ]; then
    api POST "/api/validate-csrf" "{\"csrf_token\":\"${csrf_tok}\"}"
    if assert_ok "Validate CSRF token (valid token accepted)"; then
        assert_body_contains "Valid CSRF reports validity" "valid"
    fi
    api POST "/api/validate-csrf" '{"csrf_token":"not-a-real-token"}'
    assert_status_false "Validate CSRF token (bogus token rejected)"
else
    test_skip "Validate CSRF token (valid token accepted)" "no CSRF token available"
    test_skip "Validate CSRF token (bogus token rejected)" "no CSRF token available"
fi

api GET "/api/distributed-rate-limit-test"
if assert_ok "Distributed rate-limit test"; then
    assert_field_present "Distributed rate-limit test reports identifier" "identifier"
    assert_field_present "Distributed rate-limit test reports is_limited" "is_limited"
fi

api GET "/api/rate-limit-health"
if assert_ok "Rate-limit health"; then
    assert_field_present "Rate-limit health includes data" "data"
fi

# The metrics/top/cleanup trio is gated by DashboardConfig.APIAccessed (only set
# under API-key auth). Under the suite's session auth the deterministic, real
# outcome is the Unauthorized gate; assert that rather than a data payload.
api GET "/api/rate-limit-metrics"
if assert_well_formed "Rate-limit metrics"; then
    refute_body_contains "Rate-limit metrics has no traceback" "Traceback"
fi

api GET "/api/top-limited-identifiers"
if assert_well_formed "Top limited identifiers"; then
    refute_body_contains "Top limited identifiers has no traceback" "Traceback"
fi

api POST "/api/cleanup-rate-limit-metrics" "{}"
if assert_well_formed "Cleanup rate-limit metrics"; then
    refute_body_contains "Cleanup rate-limit metrics has no traceback" "Traceback"
fi
echo ""

# =============================================================================
# Dashboard / locale / theme — dashboard.py, locale_api.py
# =============================================================================
echo "── Dashboard theme + locale catalogue ───────────────────────────────────"
api GET "/api/getDashboardTheme"
if assert_ok "Get dashboard theme"; then
    assert_field_present "Dashboard theme includes data" "data"
fi

api GET "/api/locale/available"
if assert_ok "Get available locales"; then
    assert_field_present "Available locales include data" "data"
fi
echo ""

# =============================================================================
# Pool status (read-only) — pools.py
# =============================================================================
echo "── Thread / process pool status ─────────────────────────────────────────"
api GET "/api/threadPool/status"
if assert_ok "Get thread pool status"; then
    assert_field_present "Thread pool status reports max_workers" "max_workers"
fi

api GET "/api/processPool/status"
if assert_ok "Get process pool status"; then
    assert_field_present "Process pool status reports max_workers" "max_workers"
fi
echo ""

# =============================================================================
# Utils — utils_api.py
# =============================================================================
echo "── Peer IP inventory ────────────────────────────────────────────────────"
api GET "/api/ping/getAllPeersIpAddress"
if assert_ok "Get all peers IP address"; then
    assert_field_present "Peer IP inventory includes data" "data"
fi
echo ""

# =============================================================================
# Backups inventory — snapshot_api.py
# =============================================================================
echo "── Backup inventory ─────────────────────────────────────────────────────"
api GET "/api/getAllConfigurationBackup"
if assert_ok "Get all configuration backups"; then
    assert_field_present "Backup inventory reports ExistingConfigurations" "ExistingConfigurations"
    assert_field_present "Backup inventory reports NonExistingConfigurations" "NonExistingConfigurations"
fi
echo ""

# =============================================================================
# Tor read paths — tor_api.py (verdict depends on whether Tor is running)
# =============================================================================
echo "── Tor read paths ───────────────────────────────────────────────────────"
api GET "/api/tor/plugins"
if assert_ok "Get Tor plugins"; then
    assert_field_present "Tor plugins include plugins list" "plugins"
fi

api GET "/api/tor/config"
if assert_well_formed "Get Tor config"; then
    refute_body_contains "Tor config has no traceback" "Traceback"
fi

api GET "/api/tor/process/status"
if assert_well_formed "Get Tor process status"; then
    refute_body_contains "Tor process status has no traceback" "Traceback"
fi

api GET "/api/tor/logs/files?configType=main"
if assert_well_formed "Get Tor log files"; then
    refute_body_contains "Tor log files has no traceback" "Traceback"
fi

api GET "/api/tor/logs?configType=main&lines=10"
if assert_well_formed "Get Tor logs"; then
    refute_body_contains "Tor logs has no traceback" "Traceback"
fi
echo ""

# =============================================================================
# Email readiness — email_api.py (status reflects SMTP configuration)
# =============================================================================
echo "── Email readiness ──────────────────────────────────────────────────────"
api GET "/api/email/ready"
assert_well_formed "Email ready check"
echo ""

# =============================================================================
# Config-scoped reads (need the isolated config) — realtime traffic, raw file
# round-trip, CPS adaptation read paths.
# =============================================================================
echo "── Config-scoped reads ──────────────────────────────────────────────────"
if [ "$created_config" = "1" ]; then
    # Realtime traffic
    api GET "/api/getConfigurationRealtimeTraffic?configurationName=${test_config_name}"
    if assert_ok "Get realtime traffic"; then
        assert_field_present "Realtime traffic includes data" "data"
    fi
    api GET "/api/getConfigurationRealtimeTraffic?configurationName=__nope__"
    assert_status_false "Realtime traffic for missing config rejected"

    # Raw config file read.
    api GET "/api/getConfigurationRawFile?configurationName=${test_config_name}"
    if assert_ok "Get configuration raw file"; then
        assert_field_present "Raw file includes content" "content"
    fi

    # Raw config file write round-trip.  The API JSON-escapes multi-line config
    # content, so reconstructing a faithful payload from the GET body is lossy;
    # read the on-disk file verbatim from the container instead and POST it back
    # unchanged.  updateRawConfigurationFile re-syncs the live interface, so a
    # valid round-trip proves the write path end-to-end.
    if check_container; then
        raw_json=$(container_exec "cat /etc/wireguard/${test_config_name}.conf" \
            | python3 -c "import sys,json; print(json.dumps(sys.stdin.read()), end='')" 2>/dev/null)
        if [ -n "$raw_json" ]; then
            api POST "/api/updateConfigurationRawFile" \
                "{\"configurationName\":\"${test_config_name}\",\"rawConfiguration\":${raw_json}}"
            assert_ok "Update configuration raw file (round-trip)"
        else
            test_skip "Update configuration raw file (round-trip)" "could not read config file from container"
        fi
    else
        test_skip "Update configuration raw file (round-trip)" "container not available"
    fi
    api POST "/api/updateConfigurationRawFile" '{"configurationName":"__nope__","rawConfiguration":"x"}'
    assert_status_false "Update raw file for missing config rejected"

    # CPS adaptation read paths. A wg config has no AmneziaWG CPS engine, so the
    # verdict is environment-dependent; the contract is "handled cleanly, no
    # 500/AttributeError leak", which is what we assert.
    api GET "/api/cps/adaptation/stats/${test_config_name}"
    if assert_well_formed "Get CPS adaptation stats"; then
        refute_body_contains "CPS stats has no Python error" "has no attribute"
        refute_body_contains "CPS stats has no traceback" "Traceback"
    fi
    api GET "/api/cps/adaptation/patterns/${test_config_name}"
    if assert_well_formed "Get CPS adaptation patterns"; then
        refute_body_contains "CPS patterns has no Python error" "has no attribute"
        refute_body_contains "CPS patterns has no traceback" "Traceback"
    fi
else
    test_skip "Get realtime traffic" "no isolated config"
    test_skip "Realtime traffic for missing config rejected" "no isolated config"
    test_skip "Get configuration raw file" "no isolated config"
    test_skip "Update configuration raw file (round-trip)" "no isolated config"
    test_skip "Update raw file for missing config rejected" "no isolated config"
    test_skip "Get CPS adaptation stats" "no isolated config"
    test_skip "Get CPS adaptation patterns" "no isolated config"
fi
echo ""

# =============================================================================
# sharePeer/get — public share-link fetch (peers.py).  Create a peer + share
# link, fetch it, and confirm the invalid-id path is rejected.
# =============================================================================
echo "── Public share-link fetch ──────────────────────────────────────────────"
share_id=""
share_peer_id=""
if [ "$created_config" = "1" ]; then
    api POST "/api/addPeers/${test_config_name}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
    sleep 2
    api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
    share_peer_id=$(json_field_last "id")
    if [ -n "$share_peer_id" ]; then
        api POST "/api/sharePeer/create" \
            "{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${share_peer_id}\",\"ExpireDate\":\"2099-12-31 23:59:59\"}"
        if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
            share_id=$(json_field "ShareID")
        elif [ "$(json_status)" = "false" ] && body_contains "already sharing"; then
            share_id=$(json_field "ShareID")
        fi
    fi
fi

if [ -n "$share_id" ]; then
    api GET "/api/sharePeer/get?ShareID=$(urlencode "$share_id")"
    if assert_ok "Get shared peer by ShareID"; then
        assert_field_present "Shared peer includes data" "data"
    fi
else
    test_skip "Get shared peer by ShareID" "could not create a share link"
fi

# Invalid/expired share ID is a public path that must decline, not error.
api GET "/api/sharePeer/get?ShareID=00000000-0000-0000-0000-000000000000"
assert_status_false "Get shared peer with invalid ShareID rejected"
echo ""

# Cleanup the share peer (the config itself is removed by the EXIT trap).
if [ -n "$share_peer_id" ] && [ "$created_config" = "1" ]; then
    api POST "/api/deletePeers/${test_config_name}" "{\"peers\":[\"${share_peer_id}\"]}" >/dev/null 2>&1
fi

finish_suite "Observability / Introspection API"
exit $?
