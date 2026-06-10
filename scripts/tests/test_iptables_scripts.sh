#!/bin/bash
# IPTables hook-script API tests (jq-free, logged, strict)
# Exercises "create script when empty" + read-back for PreUp/PostUp/PreDown/PostDown.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "iptables_scripts"

echo "=========================================="
echo "IPTables Script API Tests (incl. empty script create)"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Create a minimal config with no hook scripts ─────────────────────────────
test_config_name="TI_$(date +%s | cut -c6-)"
random_octet=$(( $(date +%s) % 255 ))
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(( 51820 + (random_octet % 100) )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if ! assert_ok "Create test config for iptables"; then
    finish_suite "IPTables Script API"
    exit $?
fi
sleep 1

# hook -> marker text embedded in the created script
test_hook() {
    local hook="$1" marker="$2"
    # Valid JSON: newline escaped as \n; no quotes/backslashes in content.
    local content="#!/bin/bash\n# ${marker}\n"

    api POST "/api/updateConfigTables${hook}" \
        "{\"configurationName\":\"${test_config_name}\",\"content\":\"${content}\"}"
    if assert_ok "Create ${hook} when empty"; then
        assert_field_present "${hook} create returns path" "path"
    fi

    api POST "/api/getConfigTables${hook}" \
        "{\"configurationName\":\"${test_config_name}\"}"
    if assert_ok "Get ${hook} after create"; then
        assert_body_contains "${hook} content persisted" "$marker"
    fi
}

test_hook "PreUp"    "PreUp test from API"
test_hook "PostDown" "PostDown test from API"
test_hook "PostUp"   "PostUp test from API"
test_hook "PreDown"  "PreDown test from API"

# ── Cleanup ──────────────────────────────────────────────────────────────────
api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}"
assert_ok "Cleanup test configuration"

finish_suite "IPTables Script API"
exit $?
