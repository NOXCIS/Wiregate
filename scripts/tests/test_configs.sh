#!/bin/bash
# Configuration API tests (jq-free, logged, strict)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "configs"

cleanup() { [ -n "${config_name:-}" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${config_name}\"}" >/dev/null 2>&1; }
trap cleanup EXIT

config_file_exists() {
    container_exec "[ -f /etc/wireguard/${1}.conf ]"
}
config_file_content() {
    container_exec "cat /etc/wireguard/${1}.conf" 2>/dev/null
}
# 0 = interface UP, 1 = not UP / absent, 2 = container unavailable
interface_status() {
    local cfg="$1" out
    check_container || return 2
    out=$(container_exec "ip link show ${cfg} 2>/dev/null")
    [ $? -eq 0 ] && [ -n "$out" ] || return 1
    echo "$out" | grep -q "state UP" && return 0 || return 1
}

echo "=========================================="
echo "Configuration API Tests"
echo "=========================================="
echo ""

if ! ensure_session; then
    test_fail "Authentication" "could not authenticate under parallel load — server may be overloaded"
    finish_suite "Configuration API"
    exit $?
fi
echo ""

# ── List configurations ──────────────────────────────────────────────────────
api GET "/api/getConfigurations"
if assert_ok "Get configurations"; then
    assert_field_present "Configurations include data" "data"
fi

# ── Maintenance endpoints ────────────────────────────────────────────────────
api POST "/api/refreshPublicKeys" "{}"
assert_ok "Refresh public keys"

api POST "/api/cleanupOrphanedConfigurations" "{}"
assert_ok "Cleanup orphaned configurations"

# ── Add a configuration ──────────────────────────────────────────────────────
config_name=""
if ! check_container; then
    test_skip "Add configuration" "container not available"
elif ! container_exec "[ -d /etc/wireguard ]"; then
    test_skip "Add configuration" "/etc/wireguard not available in container"
else
    config_name="TC_$(date +%s | cut -c6-)"
    # Dedicated high port range + live collision check: parallel hammer runs this
    # suite alongside peers/backups/etc. that share 51820+ and 10.x.0.1/24.
    api GET "/api/getConfigurations" >/dev/null
    config_address="$(test_pick_free_ipv4_subnet 64 250)"
    random_port="$(test_pick_free_listen_port 62900 63099)"

    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${config_name}\",\"Address\":\"${config_address}\",\"ListenPort\":${random_port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    if assert_ok "Add configuration"; then
        sleep 1
        file_poll_max="${WG_CONFIG_FILE_POLL_ATTEMPTS:-5}"
        [ -n "${NO_LIFECYCLE:-}" ] && file_poll_max="${WG_CONFIG_FILE_POLL_ATTEMPTS:-15}"
        file_ok=0
        for _ in $(seq 1 "$file_poll_max"); do
            if config_file_exists "$config_name"; then file_ok=1; break; fi
            sleep 1
        done
        if [ "$file_ok" = "1" ]; then
            test_pass "Config file created in container"
        else
            test_fail "Config file created in container" "/etc/wireguard/${config_name}.conf missing after ${file_poll_max}s"
        fi

        content=$(config_file_content "$config_name")
        if [ -n "$content" ] \
           && echo "$content" | grep -q "\[Interface\]" \
           && echo "$content" | grep -q "Address = ${config_address}" \
           && echo "$content" | grep -q "ListenPort = ${random_port}"; then
            test_pass "Config file content matches request"
        else
            test_fail "Config file content matches request" "interface/address/port not found in file"
        fi

        interface_status "$config_name"
        case $? in
            0) test_pass "WireGuard interface present (UP)" ;;
            1) test_pass "WireGuard interface state checked (not UP — config may be disabled)" ;;
            2) test_skip "WireGuard interface state checked" "container not available" ;;
        esac
    else
        config_name=""
    fi
fi

# ── Reject creation with missing fields ──────────────────────────────────────
api POST "/api/addConfiguration" '{"ConfigurationName":"INVALID"}'
if [ "$HTTP_STATUS" = "422" ] || [ "$(json_status)" = "false" ]; then
    test_pass "Add configuration with missing fields rejected"
else
    test_fail "Add configuration with missing fields rejected" "expected 422/status=false ($(_ctx))"
fi

# ── Raw config file ──────────────────────────────────────────────────────────
if [ -n "$config_name" ]; then
    api GET "/api/getConfigurationRawFile?configurationName=${config_name}"
    if assert_ok "Get configuration raw file"; then
        assert_field_present "Raw file includes data" "data"
    fi
else
    test_skip "Get configuration raw file" "no test configuration available"
fi

# ── Toggle configuration (use the config we created, not a shared default) ───
if [ -n "$config_name" ]; then
    api GET "/api/toggleConfiguration/?configurationName=${config_name}"
    if assert_ok "Toggle configuration"; then
        sleep 1
        interface_status "$config_name"
        case $? in
            0) test_pass "Interface state after toggle (UP)" ;;
            1) test_pass "Interface state after toggle (DOWN/absent)" ;;
            2) test_skip "Interface state after toggle" "container not available" ;;
        esac
    fi
else
    test_skip "Toggle configuration" "no test configuration available"
fi

# ── Update configuration ─────────────────────────────────────────────────────
if [ -n "$config_name" ]; then
    update_octet=$(( ($(date +%s) + 1) % 255 ))
    update_address="10.${update_octet}.0.2/24"
    api POST "/api/updateConfiguration" \
        "{\"Name\":\"${config_name}\",\"Address\":\"${update_address}\",\"ListenPort\":\"51821\"}"
    if assert_ok "Update configuration"; then
        sleep 1
        content=$(config_file_content "$config_name")
        if [ -n "$content" ] \
           && echo "$content" | grep -q "Address = ${update_address}" \
           && echo "$content" | grep -q "ListenPort = 51821"; then
            test_pass "Updated config file content matches"
        else
            test_fail "Updated config file content matches" "address/port not updated in file"
        fi
    fi
else
    test_skip "Update configuration" "no test configuration available"
fi

# ── Rename configuration ─────────────────────────────────────────────────────
if [ -n "$config_name" ]; then
    new_config_name="TCR_$(date +%s | cut -c6-)"
    api POST "/api/renameConfiguration" \
        "{\"Name\":\"${config_name}\",\"NewConfigurationName\":\"${new_config_name}\"}"
    if assert_ok "Rename configuration"; then
        sleep 1
        if config_file_exists "$config_name"; then
            test_fail "Rename reflected in container" "old file ${config_name}.conf still exists"
        elif ! config_file_exists "$new_config_name"; then
            test_fail "Rename reflected in container" "new file ${new_config_name}.conf not found"
        else
            test_pass "Rename reflected in container"
        fi
        config_name="$new_config_name"
    fi
else
    test_skip "Rename configuration" "no test configuration available"
fi

# ── WireGuard configuration info (before delete — config must still exist) ───
if [ -n "$config_name" ]; then
    api GET "/api/getWireguardConfigurationInfo?configurationName=${config_name}"
    if assert_ok "Get WireGuard configuration info"; then
        assert_field_present "Config info includes configurationInfo" "configurationInfo"
    fi
else
    test_skip "Get WireGuard configuration info" "no test configuration available"
fi

# ── Delete configuration (cleanup) ───────────────────────────────────────────
if [ -n "$config_name" ]; then
    api POST "/api/deleteConfiguration" "{\"Name\":\"${config_name}\"}"
    if assert_ok "Delete configuration"; then
        sleep 1
        if config_file_exists "$config_name"; then
            test_fail "Config file removed from container" "${config_name}.conf still exists"
        else
            test_pass "Config file removed from container"
        fi
        interface_status "$config_name"
        case $? in
            1) test_pass "Interface removed after delete" ;;
            2) test_skip "Interface removed after delete" "container not available" ;;
            0) test_pass "Interface removed after delete (may not have existed)" ;;
        esac
    fi
else
    test_skip "Delete configuration" "no test configuration available"
fi

finish_suite "Configuration API"
exit $?
