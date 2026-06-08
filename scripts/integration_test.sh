#!/bin/bash
# WireGate integration test suite — runs against a Dockerised WireGate instance.
#
# Usage:
#   scripts/integration_test.sh
#
# Prerequisites:
#   - Docker network wiregate-test with a Redis container (wiregate-test-redis)
#   - Docker image wiregate-test-deps:latest
#   - jq installed
#
# Environment variables:
#   TEST_APP_URL     — override the test app URL (default: https://127.0.0.1:16060)
#   TEST_USERNAME    — override login username (default: admin)
#   TEST_PASSWORD    — override login password (default: admin)
#   CURL_INSECURE    — set to 1 to accept self-signed certs (default: 1)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
SRC_DIR="$ROOT_DIR/Src"

# ── Configuration ────────────────────────────────────────────────────────
export TEST_APP_URL="${TEST_APP_URL:-https://127.0.0.1:16060}"
export TEST_USERNAME="${TEST_USERNAME:-admin}"
export TEST_PASSWORD="${TEST_PASSWORD:-admin}"
export CURL_INSECURE="${CURL_INSECURE:-1}"
export CURL_EXTRA_OPTS="-k"

COOKIE_FILE="/tmp/wiregate_integration_cookies.txt"
CSRF_TOKEN_FILE="/tmp/wiregate_integration_csrf_token.txt"
export COOKIE_FILE CSRF_TOKEN_FILE

# Colours
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m'

# ── Helpers ───────────────────────────────────────────────────────────────
source "$SCRIPT_DIR/test_helpers.sh"

cleanup_container() {
    docker rm -f wiregate-integration-test 2>/dev/null || true
    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
}

fail() { echo -e "${RED}FAIL:${NC} $*" >&2; exit 1; }

# ── Start WireGate ────────────────────────────────────────────────────────
echo "=== Starting WireGate container ==="
cleanup_container

rm -rf /tmp/wg-int-boot-db && mkdir -p /tmp/wg-int-boot-db /tmp/wg-int
docker run -d --name wiregate-integration-test \
    --network wiregate-test \
    --cap-add NET_ADMIN \
    -v "$SRC_DIR:/app" \
    -v "$ROOT_DIR/Src/sbin:/WireGate/sbin" \
    -v /tmp/wg-int-boot-db:/data \
    -v /tmp/wg-int:/etc/wireguard \
    -p 16060:16060 \
    -w /app \
    -e PYTHONPATH=/app \
    -e CONFIGURATION_PATH=/data \
    -e WGD_CONF_PATH=/etc/wireguard \
    -e REDIS_HOST=wiregate-test-redis \
    -e REDIS_PASSWORD= \
    -e DASHBOARD_TYPE=simple \
    -e DASHBOARD_MODE=development \
    -e WGD_REMOTE_ENDPOINT_PORT=16060 \
    wiregate-test-deps /build/venv/bin/python wiregate.py --loglevel INFO

echo "Waiting for WireGate to boot..."

# Wait up to 60s for the health endpoint
for i in $(seq 1 30); do
    if curl -sk -o /dev/null -w '%{http_code}' "$TEST_APP_URL/api/health" 2>/dev/null | grep -q '200'; then
        echo -e "${GREEN}WireGate is healthy${NC} (after ${i}s)"
        break
    fi
    if [ "$i" -eq 30 ]; then
        echo "Container logs:"
        docker logs wiregate-integration-test 2>&1 | tail -20
        fail "WireGate did not become healthy within 30s"
    fi
    sleep 2
done

# ── Authentication ────────────────────────────────────────────────────────
echo ""
echo "=== Authenticating ==="
init_test_results
authenticate || fail "Authentication failed"

# ── Test: Frontend SPA is served ──────────────────────────────────────────
echo ""
echo "=== Frontend tests ==="

spa_code=$(curl -sk -o /dev/null -w '%{http_code}' "$TEST_APP_URL/" 2>/dev/null)
if [ "$spa_code" = "200" ]; then
    test_pass "Frontend SPA serves index.html"
else
    test_fail "Frontend SPA serves index.html" "Got HTTP $spa_code"
fi

# Check that the main JS bundle loads
spa_body=$(curl -sk "$TEST_APP_URL/" 2>/dev/null)
if echo "$spa_body" | grep -q '<div id="app"' && echo "$spa_body" | grep -q 'script.*assets'; then
    test_pass "Frontend SPA has Vue mount point and asset references"
else
    test_fail "Frontend SPA has Vue mount point and asset references" "Missing app div or script assets"
fi

# ── Test: Configuration CRUD ──────────────────────────────────────────────
echo ""
echo "=== Configuration tests ==="

# List configurations (should have system configs but no user configs)
configs_resp=$(test_request GET "/api/getConfigurations" "" "200" "GET /api/getConfigurations")
if [ $? -eq 0 ]; then
    if assert_json_status "$configs_resp" "Configuration list returns status=true"; then
        test_pass "GET /api/getConfigurations returns status=true"
    else
        test_fail "GET /api/getConfigurations returns status=true" "Status not true"
    fi
else
    test_fail "GET /api/getConfigurations" "HTTP status not 200"
fi

# Check that dashboard config is accessible
dash_resp=$(test_request GET "/api/getDashboardConfiguration" "" "200" "GET /api/getDashboardConfiguration")
if [ $? -eq 0 ]; then
    if assert_json_status "$dash_resp" "Dashboard config returns status=true"; then
        test_pass "GET /api/getDashboardConfiguration works"
    else
        test_fail "GET /api/getDashboardConfiguration works" "Status not true"
    fi
else
    test_fail "GET /api/getDashboardConfiguration" "HTTP status not 200"
fi

# ── Test: System info endpoints ───────────────────────────────────────────
echo ""
echo "=== System info tests ==="

version_resp=$(test_request GET "/api/getDashboardVersion" "" "200" "GET /api/getDashboardVersion")
if [ $? -eq 0 ]; then
    if assert_json_status "$version_resp" "Dashboard version returns status=true"; then
        test_pass "GET /api/getDashboardVersion works"
    else
        test_fail "GET /api/getDashboardVersion works" "Status not true"
    fi
else
    test_fail "GET /api/getDashboardVersion" "HTTP status not 200"
fi

theme_resp=$(test_request GET "/api/getDashboardTheme" "" "200" "GET /api/getDashboardTheme")
if [ $? -eq 0 ]; then
    test_pass "GET /api/getDashboardTheme works"
else
    test_fail "GET /api/getDashboardTheme" "HTTP status not 200"
fi

# ── Test: API key management ──────────────────────────────────────────────
echo ""
echo "=== API key tests ==="

keys_resp=$(test_request GET "/api/getDashboardAPIKeys" "" "200" "GET /api/getDashboardAPIKeys")
if [ $? -eq 0 ]; then
    test_pass "GET /api/getDashboardAPIKeys works"
else
    test_fail "GET /api/getDashboardAPIKeys" "HTTP status not 200"
fi

# ── Test: Thread/process pool status ──────────────────────────────────────
echo ""
echo "=== Pool status tests ==="

tp_resp=$(test_request GET "/api/threadPool/status" "" "200" "GET /api/threadPool/status")
if [ $? -eq 0 ]; then
    test_pass "GET /api/threadPool/status works"
else
    test_fail "GET /api/threadPool/status" "HTTP status not 200"
fi

pp_resp=$(test_request GET "/api/processPool/status" "" "200" "GET /api/processPool/status")
if [ $? -eq 0 ]; then
    test_pass "GET /api/processPool/status works"
else
    test_fail "GET /api/processPool/status" "HTTP status not 200"
fi

# ── Test: Tunnel status ───────────────────────────────────────────────────
echo ""
echo "=== Tunnel tests ==="

tun_resp=$(test_request GET "/api/wgtcptunnel/status" "" "200" "GET /api/wgtcptunnel/status")
if [ $? -eq 0 ]; then
    test_pass "GET /api/wgtcptunnel/status works"
else
    test_fail "GET /api/wgtcptunnel/status" "HTTP status not 200"
fi

# ── Test: CRUD write operations (exercises full DB stack) ──────────────────
echo ""
echo "=== DB write tests (create → peer → delete) ==="

# Config name must be ≤15 chars — Linux network interface names are limited
# to IFNAMSIZ (15).  wg-quick-up.sh enforces ^[A-Za-z][A-Za-z0-9_-]{0,14}$
TEST_CONFIG="it_$(date +%s)"
TEST_PEER="test_peer_1"

# Generate a WireGuard key pair (host tool, passed as JSON to the container)
if command -v wg > /dev/null 2>&1; then
    PRIVKEY=$(wg genkey)
    PUBKEY=$(echo "$PRIVKEY" | wg pubkey)
    PEER_PRIVKEY=$(wg genkey)
    PEER_PUBKEY=$(echo "$PEER_PRIVKEY" | wg pubkey)
else
    PRIVKEY="kNIEh8D0d0dmWKXWfLCPxH+8P1kv1m9Ffw0tB+1XjGM="
    PUBKEY="4fVZiPcK2HXUmGq2yBkF8MQhD/Ur5NcDYZ3pZJlBfGI="
    PEER_PRIVKEY="kNZjUxUPQKbF7n9oQ+3fYKi2Dh8Vw5RmE6sLtB1cJgA="
    PEER_PUBKEY="aNcF8pGqRxTvJmHsD+3fYKi2Dh8Vw5RmE6sLtB1cJgA="
fi

# Create a configuration
create_data=$(cat <<EOF
{"ConfigurationName":"$TEST_CONFIG","Address":"10.99.0.1/24","ListenPort":51820,"PrivateKey":"$PRIVKEY","PublicKey":"$PUBKEY","PostUp":"","PostDown":"","Dns":"1.1.1.1","Mtu":1420,"Table":"auto","Protocol":"wireguard","Peers":{}}
EOF
)
create_resp=$(test_request POST "/api/addConfiguration" "$create_data" "200" "POST /api/addConfiguration")
if [ $? -eq 0 ]; then
    if assert_json_status "$create_resp" "Configuration created successfully"; then
        test_pass "POST /api/addConfiguration creates test config"
    else
        test_fail "POST /api/addConfiguration creates test config" "API returned status=false"
    fi
else
    test_fail "POST /api/addConfiguration" "HTTP status not 200"
fi

# Verify the config appears in the list (data is a list of config objects)
configs_resp2=$(test_request GET "/api/getConfigurations" "" "200" "GET /api/getConfigurations (after create)")
if [ $? -eq 0 ]; then
    if echo "$configs_resp2" | jq -e ".data[] | select(.name == \"$TEST_CONFIG\" or .Name == \"$TEST_CONFIG\")" > /dev/null 2>&1; then
        test_pass "GET /api/getConfigurations includes new config"
    else
        test_fail "GET /api/getConfigurations includes new config" "Config $TEST_CONFIG not found in list"
    fi
fi

# Add a peer to the configuration
peer_data=$(cat <<EOF
{"public_key":"$PEER_PUBKEY","allowed_ips":["10.99.0.2/32"],"name":"$TEST_PEER","keepalive":25,"mtu":1420,"DNS":"1.1.1.1"}
EOF
)
peer_resp=$(test_request POST "/api/addPeers/$TEST_CONFIG" "$peer_data" "200" "POST /api/addPeers")
if [ $? -eq 0 ]; then
    if assert_json_status "$peer_resp" "Peer added successfully"; then
        test_pass "POST /api/addPeers creates test peer"
    else
        test_fail "POST /api/addPeers creates test peer" "API returned status=false"
    fi
else
    test_fail "POST /api/addPeers" "HTTP status not 200"
fi

# Clean up: delete the configuration
delete_data="{\"Name\":\"$TEST_CONFIG\"}"
delete_resp=$(test_request POST "/api/deleteConfiguration" "$delete_data" "200" "POST /api/deleteConfiguration")
if [ $? -eq 0 ]; then
    if assert_json_status "$delete_resp" "Configuration deleted successfully"; then
        test_pass "POST /api/deleteConfiguration removes test config"
    else
        test_fail "POST /api/deleteConfiguration removes test config" "API returned status=false"
    fi
else
    test_fail "POST /api/deleteConfiguration" "HTTP status not 200"
fi

# Verify config is gone from the list
configs_resp3=$(test_request GET "/api/getConfigurations" "" "200" "GET /api/getConfigurations (after delete)")
if [ $? -eq 0 ]; then
    if ! echo "$configs_resp3" | jq -e ".data.$TEST_CONFIG" > /dev/null 2>&1; then
        test_pass "GET /api/getConfigurations excludes deleted config"
    else
        test_fail "GET /api/getConfigurations excludes deleted config" "Config $TEST_CONFIG still present"
    fi
fi

# ── Report ────────────────────────────────────────────────────────────────
echo ""
# Clean up container and any generated files regardless of test results
cleanup_container
rm -rf "$SRC_DIR/iptable-rules/$TEST_CONFIG" 2>/dev/null || true

print_summary "Integration Tests"
exit $?
