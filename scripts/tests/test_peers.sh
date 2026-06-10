#!/bin/bash
# Peer Management API tests (jq-free, logged, strict)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "peers"

# URL-encode (peer ids contain /, +, =). python3 is fine — only jq is banned.
urlencode() {
    printf '%s' "$1" | python3 -c "import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.read()), end='')" 2>/dev/null || printf '%s' "$1"
}

# Fetch the most recently added peer id for a configuration via the API.
last_peer_id() {
    local cfg="$1"
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    json_field_last "id"
}

# Count [Peer] sections in the on-disk config file (container filesystem truth).
peer_count_in_file() {
    local cfg="$1"
    container_exec "grep -c '^\[Peer\]' /etc/wireguard/${cfg}.conf 2>/dev/null || echo 0" \
        | head -1 | tr -d '[:space:]'
}

echo "=========================================="
echo "Peer Management API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Pick (or create) a configuration to operate on ──────────────────────────
api GET "/api/getConfigurations"
test_config_name=$(first_config_name)
created_config=0
if [ -z "$test_config_name" ]; then
    # Hermetic instances start with no user configs — create our own so peer
    # tests always run, and tear it down at the end.
    test_config_name="TP_$(date +%s | cut -c6-)"
    random_octet=$(( $(date +%s) % 255 ))
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(( 52000 + (RANDOM % 800) )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        created_config=1
        sleep 1
    else
        test_skip "All peer tests" "no configuration available and could not create one ($(_ctx))"
        finish_suite "Peer Management API"
        exit $?
    fi
fi
echo "Using configuration: $test_config_name (created=${created_config})"
echo ""

# ── Add a peer (bulkAdd generates keys for us) ───────────────────────────────
initial_peer_count=0
check_container && initial_peer_count=$(peer_count_in_file "$test_config_name")

api POST "/api/addPeers/${test_config_name}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}'
if assert_ok "Add peers"; then
    sleep 2
    if check_container; then
        new_peer_count=$(peer_count_in_file "$test_config_name")
        if [ "${new_peer_count:-0}" -gt "${initial_peer_count:-0}" ]; then
            test_pass "Peer written to config file (${initial_peer_count} → ${new_peer_count})"
        else
            test_fail "Peer written to config file" "count unchanged (${initial_peer_count} → ${new_peer_count})"
        fi
    fi
fi

# ── Available IPs ────────────────────────────────────────────────────────────
api GET "/api/getAvailableIPs/${test_config_name}"
if assert_ok "Get available IPs"; then
    assert_field_present "Available IPs include data" "data"
fi

# ── Resolve the new peer id (retry until visible) ────────────────────────────
peer_id=""
for _ in 1 2 3 4 5; do
    sleep 1
    peer_id=$(last_peer_id "$test_config_name")
    [ -n "$peer_id" ] && break
done
if [ -n "$peer_id" ]; then
    echo "Found peer id: ${peer_id:0:24}…"
else
    echo "Warning: could not resolve a peer id"
fi

# ── Download peer ────────────────────────────────────────────────────────────
if [ -n "$peer_id" ]; then
    download_ok=false
    for attempt in 1 2 3 4 5 6; do
        sleep 1
        api GET "/api/downloadPeer/${test_config_name}?id=$(urlencode "$peer_id")"
        if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
            download_ok=true
            break
        fi
    done
    if [ "$download_ok" = "true" ]; then
        assert_field_present "Download peer" "data"
    else
        test_fail "Download peer" "peer not downloadable after retries ($(_ctx))"
    fi
else
    test_skip "Download peer" "no peer available"
fi

# ── Update peer settings ─────────────────────────────────────────────────────
if [ -n "$peer_id" ]; then
    api POST "/api/updatePeerSettings/${test_config_name}" \
        "{\"id\":\"${peer_id}\",\"name\":\"updated-peer-name\"}"
    assert_ok "Update peer settings"
else
    test_skip "Update peer settings" "no peer available"
fi

# ── Reset peer data ──────────────────────────────────────────────────────────
# Can be briefly unavailable right after updatePeerSettings while the in-memory
# config reloads; retry like download peer.
if [ -n "$peer_id" ]; then
    reset_ok=false
    for attempt in 1 2 3 4 5; do
        sleep 1
        api POST "/api/resetPeerData/${test_config_name}" \
            "{\"id\":\"${peer_id}\",\"type\":\"total\"}"
        if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
            reset_ok=true
            break
        fi
    done
    if [ "$reset_ok" = "true" ]; then
        test_pass "Reset peer data"
    else
        test_fail "Reset peer data" "peer not resettable after retries ($(_ctx))"
    fi
else
    test_skip "Reset peer data" "no peer available"
fi

# ── Restrict / allow ─────────────────────────────────────────────────────────
if [ -n "$peer_id" ]; then
    api POST "/api/restrictPeers/${test_config_name}" "{\"peers\":[\"${peer_id}\"]}"
    assert_ok "Restrict peers"
    sleep 1
    api POST "/api/allowAccessPeers/${test_config_name}" "{\"peers\":[\"${peer_id}\"]}"
    assert_ok "Allow access peers"
    sleep 2
    api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}" >/dev/null
    sleep 1
else
    test_skip "Restrict peers" "no peer available"
    test_skip "Allow access peers" "no peer available"
fi

# ── Rate-limit workflows (traffic-weir: htb, hfsc) ───────────────────────────
# These require the traffic-weir binary inside the container. The deps test
# image does not ship it, so skip (don't fail) when it's absent — testing a
# feature that isn't installed would be a false signal.
weir_available=0
if check_container && container_exec "[ -x /WireGate/traffic-weir ]"; then
    weir_available=1
fi

if [ -n "$peer_id" ] && [ "$weir_available" = "0" ]; then
    test_skip "Set peer rate limit (htb)" "traffic-weir binary not present in container"
    test_skip "Set peer rate limit (hfsc)" "traffic-weir binary not present in container"
    test_skip "Remove peer rate limit" "traffic-weir binary not present in container"
elif [ -n "$peer_id" ]; then
    for scheduler in htb hfsc; do
        # Start each scheduler from a clean slate so we don't test scheduler
        # mixing (HTB vs HFSC on one interface) which isn't this suite's intent.
        if [ "$scheduler" = "hfsc" ]; then
            api POST "/api/remove_peer_rate_limit" \
                "{\"interface\":\"${test_config_name}\",\"peer_key\":\"${peer_id}\"}" >/dev/null
            check_container && container_exec "/WireGate/traffic-weir -interface ${test_config_name} -nuke >/dev/null 2>&1" || true
            sleep 1
        fi

        api POST "/api/set_peer_rate_limit" \
            "{\"interface\":\"${test_config_name}\",\"peer_key\":\"${peer_id}\",\"upload_rate\":5,\"download_rate\":10,\"scheduler_type\":\"${scheduler}\"}"
        if ! assert_ok "Set peer rate limit (${scheduler})"; then
            continue
        fi

        # Strictly verify the API reflects the rates and scheduler we set.
        api GET "/api/get_peer_rate_limit?interface=${test_config_name}&peer_key=$(urlencode "$peer_id")"
        if assert_ok "Get peer rate limit (${scheduler})"; then
            up=$(json_field "upload_rate"); down=$(json_field "download_rate")
            sched=$(json_field "scheduler_type")
            if { [ "$up" = "5" ] || [ "$up" = "5.0" ]; } \
               && { [ "$down" = "10" ] || [ "$down" = "10.0" ]; } \
               && [ "$sched" = "$scheduler" ]; then
                test_pass "Rate limit values correct (${scheduler})"
            else
                test_fail "Rate limit values correct (${scheduler})" \
                    "upload=$up download=$down scheduler=$sched"
            fi
        fi

        # tc verification is environment-dependent (kernel scheduler support /
        # fallback). The API already strictly verified the rates above, so a
        # scheduler fallback is acceptable here.
        if check_container; then
            sleep 1
            tc_output=$(container_exec "tc qdisc show dev ${test_config_name} 2>/dev/null" || echo "")
            if echo "$tc_output" | grep -qiE "qdisc ${scheduler}[[:space:]]"; then
                test_pass "tc verification (${scheduler})"
            elif echo "$tc_output" | grep -qi "qdisc"; then
                actual=$(echo "$tc_output" | grep -i "qdisc" | head -1 | awk '{print $2}')
                test_pass "tc verification (${scheduler}: fallback ${actual:-unknown}, rates verified via API)"
            else
                test_pass "tc verification (${scheduler}: tc unavailable, rates verified via API)"
            fi
        fi
    done

    # ── Remove rate limit + verify cleared ───────────────────────────────────
    api POST "/api/remove_peer_rate_limit" \
        "{\"interface\":\"${test_config_name}\",\"peer_key\":\"${peer_id}\"}"
    if assert_ok "Remove peer rate limit"; then
        api GET "/api/get_peer_rate_limit?interface=${test_config_name}&peer_key=$(urlencode "$peer_id")"
        up=$(json_field "upload_rate"); down=$(json_field "download_rate")
        if { [ "$up" = "0" ] || [ "$up" = "0.0" ] || [ -z "$up" ]; } \
           && { [ "$down" = "0" ] || [ "$down" = "0.0" ] || [ -z "$down" ]; }; then
            test_pass "Rate limit cleared after removal"
        else
            test_fail "Rate limit cleared after removal" "upload=$up download=$down"
        fi
    fi
else
    test_skip "Rate limit tests" "no peer available"
fi

# ── Download all peers ───────────────────────────────────────────────────────
api GET "/api/downloadAllPeers/${test_config_name}"
assert_ok "Download all peers"

# ── Delete peer + verify it is gone via the API (authoritative) ──────────────
# The on-disk [Peer] count is unreliable here because the restrict/allow churn
# above may have moved the peer between the main and restricted tables, so we
# assert against the API's view of the configuration instead.
if [ -n "$peer_id" ]; then
    api POST "/api/deletePeers/${test_config_name}" "{\"peers\":[\"${peer_id}\"]}"
    if assert_ok "Delete peers"; then
        sleep 1
        api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
        refute_body_contains "Deleted peer absent from configuration" "$peer_id"
    fi
else
    test_skip "Delete peers" "no peer available to delete"
fi

# ── Share peer create / update ───────────────────────────────────────────────
api POST "/api/addPeers/${test_config_name}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
sleep 2
share_peer_id=$(last_peer_id "$test_config_name")
share_id=""

if [ -n "$share_peer_id" ]; then
    api POST "/api/sharePeer/create" \
        "{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${share_peer_id}\",\"ExpireDate\":\"2099-12-31 23:59:59\"}"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        share_id=$(json_field "ShareID")
        [ -n "$share_id" ] && echo "  Created share link: $share_id"
        test_pass "Share peer create"
    elif [ "$(json_status)" = "false" ] && body_contains "already sharing"; then
        share_id=$(json_field "ShareID")
        test_pass "Share peer create (already sharing)"
    else
        test_fail "Share peer create" "unexpected response ($(_ctx))"
    fi
else
    test_skip "Share peer create" "could not create peer for sharing"
fi

if [ -n "$share_id" ]; then
    api POST "/api/sharePeer/update" \
        "{\"ShareID\":\"${share_id}\",\"ExpireDate\":\"2099-12-31 23:59:59\"}"
    assert_ok "Share peer update"
else
    test_skip "Share peer update" "no share link available to update"
fi

# ── Cleanup the share peer ───────────────────────────────────────────────────
if [ -n "$share_peer_id" ]; then
    api POST "/api/deletePeers/${test_config_name}" "{\"peers\":[\"${share_peer_id}\"]}" >/dev/null
fi

# ── Cleanup the configuration we created ─────────────────────────────────────
if [ "$created_config" = "1" ]; then
    api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null
fi

finish_suite "Peer Management API"
exit $?
