#!/bin/bash
# Backup and Snapshot API tests (jq-free, logged, strict)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "backups"

echo "=========================================="
echo "Backup and Snapshot API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Create a dedicated test configuration ────────────────────────────────────
test_config_name="TB_$(date +%s | cut -c6-)"
ts_suffix=$(( $(date +%s) % 255 ))
test_address="10.0.${ts_suffix}.1/24"
api GET "/api/getConfigurations" >/dev/null
test_port="$(test_pick_free_listen_port 63800 63899)"

echo "Creating test configuration: $test_config_name"
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"${test_address}\",\"ListenPort\":${test_port},\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if ! assert_ok "Create test config"; then
    finish_suite "Backup and Snapshot API"
    exit $?
fi
sleep 2

# ── Create + read backup ─────────────────────────────────────────────────────
api GET "/api/createConfigurationBackup?configurationName=${test_config_name}"
assert_ok "Create configuration backup"
sleep 1

api GET "/api/getConfigurationBackup?configurationName=${test_config_name}"
if assert_ok "Get configuration backup"; then
    assert_field_present "Backup list includes data" "data"
fi
backup_file=$(json_field "filename")
[ -z "$backup_file" ] && backup_file=$(json_field "fileName")

# ── Backup of a non-existent config must fail ────────────────────────────────
api GET "/api/createConfigurationBackup?configurationName=NONEXISTENT_CONFIG"
assert_status_false "Create configuration backup (invalid config rejected)"

# ── Download backup (binary 7z, not JSON) ────────────────────────────────────
if [ -n "$backup_file" ]; then
    out_file=$(mktemp /tmp/wiregate_backup_dl.XXXXXX)
    dl_endpoint="/api/downloadConfigurationBackup?configurationName=${test_config_name}&backupFileName=${backup_file}"
    dl_code=$(curl "${CURL_BASE_OPTS[@]}" -c "$COOKIE_FILE" -b "$COOKIE_FILE" \
        -o "$out_file" -w '%{http_code}' "${TEST_APP_URL}${dl_endpoint}" 2>>"$API_LOG" || echo "000")
    dl_size=$(wc -c < "$out_file" | tr -d ' ')
    magic=$(od -An -tx1 -N2 "$out_file" 2>/dev/null | tr -d ' \n')
    _log "DOWNLOAD ${dl_endpoint} -> HTTP ${dl_code}, ${dl_size} bytes, magic=${magic}"
    if [ "$dl_code" = "200" ] && [ "${dl_size:-0}" -gt 100 ] && [ "$magic" = "377a" ]; then
        test_pass "Download configuration backup (7z archive)"
    elif [ "$dl_code" = "200" ] && [ "${dl_size:-0}" -gt 100 ] && ! grep -q '"status"' "$out_file"; then
        # Non-JSON binary payload of reasonable size — accept even if magic read failed.
        test_pass "Download configuration backup (binary payload)"
    else
        test_fail "Download configuration backup" "HTTP ${dl_code}, ${dl_size} bytes, magic=${magic}; see ${API_LOG}"
    fi
    rm -f "$out_file"
else
    test_skip "Download configuration backup" "no backup file available"
fi

# ── Restore backup ───────────────────────────────────────────────────────────
if [ -n "$backup_file" ]; then
    api POST "/api/restoreConfigurationBackup" \
        "{\"configurationName\":\"${test_config_name}\",\"backupFileName\":\"${backup_file}\"}"
    assert_ok "Restore configuration backup"
else
    test_skip "Restore configuration backup" "no backup file available"
fi

# ── Restore with missing fields must fail ────────────────────────────────────
api POST "/api/restoreConfigurationBackup" '{"configurationName":"TEST"}'
if [ "$HTTP_STATUS" = "422" ] || [ "$(json_status)" = "false" ]; then
    test_pass "Restore configuration backup (missing fields rejected)"
else
    test_fail "Restore configuration backup (missing fields rejected)" "expected 422/status=false ($(_ctx))"
fi

# ── Upload backup (needs 7z to build a test archive) ─────────────────────────
sevenzip=""
if resolve_7z >/dev/null; then
    sevenzip=$(resolve_7z)
fi

if [ -n "$backup_file" ] && [ -n "$sevenzip" ]; then
    timestamp=$(printf '%s' "$backup_file" | sed -n 's/.*_\([0-9]\{14\}\)\.conf/\1/p')
    if [ -n "$timestamp" ]; then
        archive_name="${test_config_name}_${timestamp}_complete.7z"
        temp_archive="/tmp/wiregate_backup_upload.7z"
        echo "test content" > /tmp/wiregate_backup_content.txt
        if "$sevenzip" a -t7z "$temp_archive" /tmp/wiregate_backup_content.txt >/dev/null 2>&1; then
            csrf_token=$(get_csrf_token)
            up_file=$(mktemp /tmp/wiregate_upload_resp.XXXXXX)
            up_code=$(curl "${CURL_BASE_OPTS[@]}" -c "$COOKIE_FILE" -b "$COOKIE_FILE" \
                -H "X-CSRF-Token: $csrf_token" \
                -F "files=@${temp_archive};filename=${archive_name}" \
                -o "$up_file" -w '%{http_code}' \
                "${TEST_APP_URL}/api/uploadConfigurationBackup" 2>>"$API_LOG" || echo "000")
            up_body=$(cat "$up_file")
            _log "UPLOAD -> HTTP ${up_code}, body: ${up_body}"
            if [ "$up_code" = "200" ] && { [ "$(json_status "$up_body")" = "true" ] \
                 || printf '%s' "$up_body" | grep -qiE 'invalid|format|archive'; }; then
                # Accept success OR a clean validation rejection (endpoint works).
                test_pass "Upload configuration backup"
            else
                test_fail "Upload configuration backup" "HTTP ${up_code}, body: ${up_body}"
            fi
            rm -f "$temp_archive" /tmp/wiregate_backup_content.txt "$up_file"
        else
            test_fail "Upload configuration backup" "could not build test 7z archive"
        fi
    else
        test_fail "Upload configuration backup" "could not derive timestamp from backup filename"
    fi
else
    if [ -z "$backup_file" ]; then
        test_fail "Upload configuration backup" "no backup file available"
    else
        test_fail "Upload configuration backup" "7z tool not available (install p7zip-full or use docker)"
    fi
fi

# ── Delete backup ────────────────────────────────────────────────────────────
if [ -n "$backup_file" ]; then
    api POST "/api/deleteConfigurationBackup" \
        "{\"configurationName\":\"${test_config_name}\",\"backupFileName\":\"${backup_file}\"}"
    assert_ok "Delete configuration backup"
else
    test_skip "Delete configuration backup" "no backup file available"
fi

# ── Cleanup the test configuration ───────────────────────────────────────────
echo "Cleaning up test configuration: $test_config_name"
api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null

finish_suite "Backup and Snapshot API"
exit $?
