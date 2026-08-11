#!/bin/bash
# Cloudflare Zero Trust Tunnel API tests (jq-free, logged, strict)
#
# Opt-in live suite: exercising the real Cloudflare API requires credentials,
# so this suite SKIPs unless WG_CF_E2E=1 (normal CI never fails on missing
# creds). Run it against an already-up stack:
#
#   WG_CF_E2E=1 NO_LIFECYCLE=1 bash scripts/tests/test_cloudflare_tunnel.sh
#   WG_CF_E2E=1 bash scripts/tests/run_suite.sh cloudflare_tunnel
#
# Stack must have CF_API_TOKEN/CF_ACCOUNT_ID/CF_ZONE_ID (+CF_ENC_KEY for
# dashboard-stored secrets) configured in .env.
#
# The suite provisions its own isolated CF_<rand> configuration, enables a
# Cloudflare tunnel for it (API-managed), verifies status/DB persistence and
# the loopback bind of the wg-tcp-tunnel server, tests idempotent re-enable,
# then disables and deletes everything via an EXIT trap.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "cloudflare_tunnel"

echo "=========================================="
echo "Cloudflare Zero Trust Tunnel API Tests"
echo "=========================================="
echo ""

if [ "${WG_CF_E2E:-0}" != "1" ]; then
    echo "SKIP: test_cloudflare_tunnel requires real Cloudflare credentials."
    echo "      Set WG_CF_E2E=1 (plus CF_API_TOKEN/CF_ACCOUNT_ID/CF_ZONE_ID in .env)"
    echo "      to run this suite."
    finish_suite "Cloudflare Tunnel (skipped: WG_CF_E2E != 1)"
    exit 0
fi

ensure_session || exit 1
echo ""

# ── Isolated scratch configuration ──────────────────────────────────────────
CF_CONFIG="CF_$(date +%s)_${RANDOM}"
CF_TCP_PORT=""
CF_SCRATCH_CREATED=0

cleanup() {
    # Disable the Cloudflare tunnel first (removes hostname + stops cloudflared
    # when no routes remain), then drop the scratch config.
    if [ "${CF_SCRATCH_CREATED:-0}" = "1" ]; then
        api POST "/api/cloudflare/tunnel/disable/${CF_CONFIG}" '{}'
        api POST "/api/deleteConfiguration" "{\"Name\":\"${CF_CONFIG}\"}" >/dev/null 2>&1
    fi
}
trap cleanup EXIT

# ── Settings round-trip (masked secrets) ────────────────────────────────────
api GET "/api/cloudflare/settings"
if assert_ok "Get Cloudflare settings"; then
    assert_field_present "Settings include account_id" "account_id"
    assert_field_present "Settings include zone" "zone"
fi

# ── Verify credentials (requires a live token) ──────────────────────────────
api GET "/api/cloudflare/settings"
if [ "$(json_field "api_token")" != "" ]; then
    api POST "/api/cloudflare/verify" '{}'
    assert_ok "Verify Cloudflare API token"
else
    api POST "/api/cloudflare/verify" '{}'
    assert_well_formed "Verify Cloudflare API token (no token configured)"
fi

# ── Provision an isolated config ─────────────────────────────────────────────
srv_priv="$(client_genkey)"
srv_pub="$(client_pubkey "$srv_priv")"
api GET "/api/getConfigurations"
USED_PORTS="$(printf '%s' "$HTTP_BODY" | grep -oE '"ListenPort"[[:space:]]*:[[:space:]]*[0-9]+' | grep -oE '[0-9]+$')"
CF_WG_PORT=""
for candidate in $(seq 51940 52040); do
    if ! printf '%s\n' "$USED_PORTS" | grep -qx "$candidate"; then
        CF_WG_PORT="$candidate"
        break
    fi
done
[ -z "$CF_WG_PORT" ] && CF_WG_PORT=51940

api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${CF_CONFIG}\",\"Address\":\"10.99.0.1/24\",\"ListenPort\":${CF_WG_PORT},\"PrivateKey\":\"${srv_priv}\",\"PublicKey\":\"${srv_pub}\",\"Protocol\":\"wireguard\"}"
if ! assert_ok "Create scratch config ${CF_CONFIG}"; then
    finish_suite "Cloudflare Tunnel (live)"
    exit $?
fi
CF_SCRATCH_CREATED=1

# Pick a free TCP port for the wg-tcp-tunnel server (4430-4440 range).
api GET "/api/wgtcptunnel/routes"
USED_TCP="$(printf '%s' "$HTTP_BODY" | grep -oE '"tcp_port"[[:space:]]*:[[:space:]]*[0-9]+' | grep -oE '[0-9]+$')"
for candidate in $(seq 4430 4460); do
    if ! printf '%s\n' "$USED_TCP" | grep -qx "$candidate"; then
        CF_TCP_PORT="$candidate"
        break
    fi
done
[ -z "$CF_TCP_PORT" ] && CF_TCP_PORT=4461

# ── Enable: one-click tunnel provisioning ────────────────────────────────────
api POST "/api/cloudflare/tunnel/enable/${CF_CONFIG}" \
    "{\"tcp_port\":${CF_TCP_PORT},\"managed\":\"api\"}"
if assert_ok "Enable Cloudflare tunnel for ${CF_CONFIG}"; then
    assert_field_present "Enable returns hostname" "hostname"
fi

# The wg-tcp-tunnel server must exist, be running, and bind 127.0.0.1 only
# (never publicly reachable — only via the Cloudflare carrier).
api GET "/api/wgtcptunnel/status"
if assert_ok "wg-tcp-tunnel server status after enable"; then
    if printf '%s' "$HTTP_BODY" | grep -q "${CF_TCP_PORT}" \
       && printf '%s' "$HTTP_BODY" | grep -q '127.0.0.1'; then
        test_pass "Server for ${CF_CONFIG} binds 127.0.0.1:${CF_TCP_PORT}"
    else
        test_fail "Server for ${CF_CONFIG} binds 127.0.0.1:${CF_TCP_PORT}" \
            "expected bind_address 127.0.0.1 and port ${CF_TCP_PORT}; $(_ctx)"
    fi
fi

# Cloudflare status must list the route as enabled.
api GET "/api/cloudflare/tunnel/status"
if assert_ok "Get Cloudflare tunnel status after enable"; then
    if printf '%s' "$HTTP_BODY" | grep -q "\"config_name\":\"${CF_CONFIG}\"" \
       && printf '%s' "$HTTP_BODY" | grep -q '"status":"enabled"'; then
        test_pass "Route for ${CF_CONFIG} is listed as enabled"
    else
        test_fail "Route for ${CF_CONFIG} is listed as enabled" \
            "route not found in status; $(_ctx)"
    fi
fi

# ── Idempotent re-enable ─────────────────────────────────────────────────────
api POST "/api/cloudflare/tunnel/enable/${CF_CONFIG}" \
    "{\"tcp_port\":${CF_TCP_PORT},\"managed\":\"api\"}"
assert_ok "Re-enable is idempotent"

# ── Peer config carries the Cloudflare directives ───────────────────────────
# downloadPeer emits WgTcpTunnelCloudflareHostname/Port once a CF route exists
# and the peer has the per-peer wgtcptunnel_enabled toggle on.
peer_priv="$(client_genkey)"
PEER_KEY="$(client_pubkey "$peer_priv")"
api POST "/api/addPeers/${CF_CONFIG}" \
    "{\"public_key\":\"${PEER_KEY}\",\"allowed_ips\":[\"10.99.0.2/32\"],\"name\":\"cf-client\",\"wgtcptunnel_enabled\":true}"
assert_ok "Register peer with wgtcptunnel_enabled on ${CF_CONFIG}"

api GET "/api/downloadPeer/${CF_CONFIG}?id=${PEER_KEY}"
if assert_ok "Download peer config with Cloudflare directives"; then
    CF_PEER_TEXT="$(json_field "file")"
    if printf '%s' "$CF_PEER_TEXT" | grep -q "WgTcpTunnelCloudflareHostname"; then
        test_pass "Peer config emits WgTcpTunnelCloudflareHostname"
    else
        test_fail "Peer config emits WgTcpTunnelCloudflareHostname" \
            "missing directive; file: $(printf '%s' "$CF_PEER_TEXT" | head -c 400)"
    fi
fi

# ── Disable: cleanup ─────────────────────────────────────────────────────────
api POST "/api/cloudflare/tunnel/disable/${CF_CONFIG}" '{}'
assert_ok "Disable Cloudflare tunnel for ${CF_CONFIG}"

api GET "/api/cloudflare/tunnel/status"
if assert_ok "Get Cloudflare tunnel status after disable"; then
    if printf '%s' "$HTTP_BODY" | grep -q "\"config_name\":\"${CF_CONFIG}\""; then
        test_fail "Route for ${CF_CONFIG} removed after disable" "still listed; $(_ctx)"
    else
        test_pass "Route for ${CF_CONFIG} removed after disable"
    fi
fi

# wg-tcp-tunnel route cleanup: disabling the Cloudflare tunnel leaves the
# wg-tcp-tunnel route in place (it is a separate feature); drop it here so the
# scratch config cleanup is complete.
api POST "/api/wgtcptunnel/disable/${CF_CONFIG}" '{}'
assert_ok "Disable wg-tcp-tunnel route for ${CF_CONFIG}"

CF_SCRATCH_CREATED=0
api POST "/api/deleteConfiguration" "{\"Name\":\"${CF_CONFIG}\"}"
assert_ok "Delete scratch config ${CF_CONFIG}"

finish_suite "Cloudflare Tunnel (live)"
exit $?
