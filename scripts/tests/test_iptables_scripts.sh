#!/bin/bash
# IPTables script API tests – including "add script when empty" (PreUp/PostUp/PreDown/PostDown)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

# Initialize test results
init_test_results
suite_start_time=$(date +%s)

echo "=========================================="
echo "IPTables Script API Tests (incl. empty script create)"
echo "=========================================="
echo ""

# Check for existing session first, authenticate only if needed
if ! check_session 2>/dev/null; then
    echo "Authenticating..."
    rm -f "$COOKIE_FILE"
    if ! authenticate; then
        echo "Failed to authenticate" >&2
        exit 1
    fi
    echo "Authentication successful"
else
    echo "Using existing session"
fi
echo ""

# Create a minimal test configuration (no PreUp/PostUp/PreDown/PostDown) so we can test "create when empty"
test_config_name="TEST_IPTABLES_$(date +%s)"
random_octet=$(($(date +%s) % 255))
test_address="10.${random_octet}.0.1/24"
test_port=$((51820 + (random_octet % 100)))

config_data=$(jq -n \
    --arg name "$test_config_name" \
    --arg address "$test_address" \
    --arg port "$test_port" \
    '{
        ConfigurationName: $name,
        Address: $address,
        ListenPort: ($port | tonumber),
        PrivateKey: "",
        Protocol: "wg"
    }')

echo "Creating minimal test configuration: $test_config_name (no PreUp/PostDown)"
if ! response=$(test_request "POST" "/api/addConfiguration" "$config_data" 200 "Create test config for iptables"); then
    echo "Failed to create test configuration, skipping iptables script tests" >&2
    test_skip "Create PreUp when empty" "No test configuration available"
    test_skip "Get PreUp after create" "No test configuration available"
    test_skip "Create PostDown when empty" "No test configuration available"
    test_skip "Get PostDown after create" "No test configuration available"
    suite_end_time=$(date +%s)
    mkdir -p test-results
    generate_json_report "iptables_scripts" "$suite_start_time" "$suite_end_time" "test-results/api-tests-iptables-scripts.json" || true
    if print_summary "IPTables Script API"; then
        exit 0
    else
        exit 1
    fi
fi

if ! assert_json_status "$response" "Create test config for iptables"; then
    echo "API returned failure creating config: $(echo "$response" | jq -r '.message // "Unknown error"')" >&2
    test_skip "Create PreUp when empty" "Config creation failed"
    test_skip "Get PreUp after create" "Config creation failed"
    test_skip "Create PostDown when empty" "Config creation failed"
    test_skip "Get PostDown after create" "Config creation failed"
    suite_end_time=$(date +%s)
    mkdir -p test-results
    generate_json_report "iptables_scripts" "$suite_start_time" "$suite_end_time" "test-results/api-tests-iptables-scripts.json" || true
    if print_summary "IPTables Script API"; then
        exit 0
    else
        exit 1
    fi
fi

sleep 1

# Test: Create PreUp script when empty (POST updateConfigTablesPreUp with content; no existing script)
test_name="Create PreUp when empty"
preup_content='#!/bin/bash
# PreUp test from API - created when empty
'
update_data=$(jq -n \
    --arg configName "$test_config_name" \
    --arg content "$preup_content" \
    '{ configurationName: $configName, content: $content }')

if response=$(test_request "POST" "/api/updateConfigTablesPreUp" "$update_data" 200 "$test_name"); then
    if assert_json_status "$response" "$test_name"; then
        path=$(echo "$response" | jq -r '.data.path // empty')
        if [ -n "$path" ] && [ "$path" != "null" ]; then
            test_pass "$test_name"
        else
            test_fail "$test_name" "Expected data.path in response (create when empty)"
        fi
    else
        test_fail "$test_name" "API returned status=false: $(echo "$response" | jq -r '.message // "Unknown error"')"
    fi
else
    test_fail "$test_name" "Request failed"
fi

# Test: Get PreUp script content after create (data.contents is path -> content object)
test_name="Get PreUp after create"
get_data=$(jq -n --arg configName "$test_config_name" '{ configurationName: $configName }')
if response=$(test_request "POST" "/api/getConfigTablesPreUp" "$get_data" 200 "$test_name"); then
    if assert_json_status "$response" "$test_name"; then
        first_content=$(echo "$response" | jq -r '.data.contents | to_entries[0].value // empty')
        if [ -n "$first_content" ] && [ "$first_content" != "null" ] && echo "$first_content" | grep -q "PreUp test from API"; then
            test_pass "$test_name"
        else
            test_fail "$test_name" "Expected script contents to contain 'PreUp test from API'"
        fi
    else
        test_fail "$test_name" "API returned status=false"
    fi
else
    test_fail "$test_name" "Request failed"
fi

# Test: Create PostDown script when empty
test_name="Create PostDown when empty"
postdown_content='#!/bin/bash
# PostDown test from API - created when empty
'
update_data=$(jq -n \
    --arg configName "$test_config_name" \
    --arg content "$postdown_content" \
    '{ configurationName: $configName, content: $content }')

if response=$(test_request "POST" "/api/updateConfigTablesPostDown" "$update_data" 200 "$test_name"); then
    if assert_json_status "$response" "$test_name"; then
        path=$(echo "$response" | jq -r '.data.path // empty')
        if [ -n "$path" ] && [ "$path" != "null" ]; then
            test_pass "$test_name"
        else
            test_fail "$test_name" "Expected data.path in response (create when empty)"
        fi
    else
        test_fail "$test_name" "API returned status=false: $(echo "$response" | jq -r '.message // "Unknown error"')"
    fi
else
    test_fail "$test_name" "Request failed"
fi

# Test: Get PostDown script content after create (data.contents is path -> content object)
test_name="Get PostDown after create"
get_data=$(jq -n --arg configName "$test_config_name" '{ configurationName: $configName }')
if response=$(test_request "POST" "/api/getConfigTablesPostDown" "$get_data" 200 "$test_name"); then
    if assert_json_status "$response" "$test_name"; then
        first_content=$(echo "$response" | jq -r '.data.contents | to_entries[0].value // empty')
        if [ -n "$first_content" ] && [ "$first_content" != "null" ] && echo "$first_content" | grep -q "PostDown test from API"; then
            test_pass "$test_name"
        else
            test_fail "$test_name" "Expected script contents to contain 'PostDown test from API'"
        fi
    else
        test_fail "$test_name" "API returned status=false"
    fi
else
    test_fail "$test_name" "Request failed"
fi

# Cleanup: delete test configuration (optional; keeps test env clean)
test_name="Cleanup test configuration"
del_data=$(jq -n --arg name "$test_config_name" '{ Name: $name }')
if response=$(test_request "POST" "/api/deleteConfiguration" "$del_data" 200 "$test_name"); then
    if assert_json_status "$response" "$test_name"; then
        test_pass "$test_name"
    else
        test_skip "$test_name" "Delete returned status=false (config may already be removed)"
    fi
else
    test_skip "$test_name" "Delete request failed"
fi

# Generate report and summary
suite_end_time=$(date +%s)
mkdir -p test-results
generate_json_report "iptables_scripts" "$suite_start_time" "$suite_end_time" "test-results/api-tests-iptables-scripts.json" || true

if print_summary "IPTables Script API"; then
    exit 0
else
    exit 1
fi
