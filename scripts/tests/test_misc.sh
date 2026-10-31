#!/bin/bash
# Miscellaneous API endpoint tests (jq-free, logged, strict)
# Covers: database/config, locale/update, peer schedule jobs,
#          CPS adaptation trigger, wg-tcp-tunnel enable/disable.
#          (LDAP settings/connection/login are covered in test_infra.sh.)
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "misc"

cleanup() { [ "$created_config" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null 2>&1; }
trap cleanup EXIT

echo "=========================================="
echo "Miscellaneous API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Always create our own isolated configuration ─────────────────────────────
created_config=0
test_config_name="TM_$(date +%s | cut -c6-)"
random_octet=$(test_random_subnet_octet)
api GET "/api/getConfigurations" >/dev/null
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(test_pick_free_listen_port 63500 63599),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    created_config=1
    sleep 1
    echo "Created isolated config: $test_config_name"
else
    test_config_name=""
fi

# ── Database config ──────────────────────────────────────────────────────────
# Pool tuning may be a no-op (status=false) on SQLite/simple mode; verify the
# endpoint responds correctly rather than asserting it changed anything.
api POST "/api/database/config" '{"pool_size":5,"max_overflow":10}'
assert_well_formed "Update database config"

# ── Locale ───────────────────────────────────────────────────────────────────
api POST "/api/locale/update" '{"lang_id":"en"}'
assert_ok "Update locale"

api POST "/api/locale/update" '{}'
assert_status_false "Update locale (missing lang_id rejected)"

# ── LDAP settings ────────────────────────────────────────────────────────────
# Full LDAP coverage (connection, settings round-trip, and a real LDAP login)
# lives in test_infra.sh against the OpenLDAP sidecar.

# ── Peer schedule jobs ───────────────────────────────────────────────────────
if [ -n "$test_config_name" ]; then
    api POST "/api/addPeers/${test_config_name}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
    sleep 2
    api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
    job_peer_id=$(json_field_last "id")

    if [ -n "$job_peer_id" ]; then
        # The delete endpoint matches on JobID, and save does not return the
        # generated id, so we supply our own short JobID (<=10 chars, which
        # saveJob preserves) and reuse it for deletion — the correct API usage.
        #
        # Condition must NOT be true yet: non-weekly jobs that fire are
        # auto-deleted by the 15s scheduler (see PeerJobs.runJob). A
        # total_data eq 0 job on a fresh peer races with that cleanup and
        # flakes under parallel hammer with "Job not found" on delete.
        job_id="tj$(printf '%04x%04x' $((${BASHPID:-$$} % 65536)) $((RANDOM % 65536)))"
        api POST "/api/savePeerScheduleJob/" \
            "{\"Job\":{\"JobID\":\"${job_id}\",\"Configuration\":\"${test_config_name}\",\"Peer\":\"${job_peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"lgt\",\"Value\":\"2099-12-31 23:59:59\"}}"
        assert_ok "Save peer schedule job"

        api GET "/api/getPeerScheduleJobLogs/${test_config_name}"
        assert_ok "Get peer schedule job logs"

        api POST "/api/deletePeerScheduleJob/" \
            "{\"Job\":{\"JobID\":\"${job_id}\",\"Configuration\":\"${test_config_name}\",\"Peer\":\"${job_peer_id}\"}}"
        assert_ok "Delete peer schedule job"

        api POST "/api/deletePeers/${test_config_name}" "{\"peers\":[\"${job_peer_id}\"]}" >/dev/null
    else
        test_skip "Peer schedule job tests" "could not create peer for job testing"
    fi
else
    test_skip "Peer schedule job tests" "no configuration available"
fi

# ── CPS adaptation trigger ───────────────────────────────────────────────────
# A wg interface has no AmneziaWG CPS adaptation, so status may be false; what we
# must never see is a Python error (e.g. AttributeError) leaking into the body,
# which would mean the endpoint mishandled the request rather than declining it.
if [ -n "$test_config_name" ]; then
    api POST "/api/cps/adaptation/trigger/${test_config_name}" '{}'
    if assert_well_formed "CPS adaptation trigger"; then
        refute_body_contains "CPS adaptation trigger has no Python error" "has no attribute"
        refute_body_contains "CPS adaptation trigger has no traceback" "Traceback"
    fi
else
    test_skip "CPS adaptation trigger" "no configuration available"
fi

# ── wg-tcp-tunnel enable/disable ─────────────────────────────────────────────
# Requires the wg-tcp-tunnel binary; status=false is a valid outcome when the
# binary is absent. Verify the endpoint responds correctly.
if [ -n "$test_config_name" ]; then
    api POST "/api/wgtcptunnel/enable/${test_config_name}" '{"tunnel_port":"4443"}'
    assert_well_formed "Enable wg-tcp-tunnel"

    api POST "/api/wgtcptunnel/disable/${test_config_name}" '{}'
    assert_well_formed "Disable wg-tcp-tunnel"
else
    test_skip "Enable wg-tcp-tunnel" "no configuration available"
    test_skip "Disable wg-tcp-tunnel" "no configuration available"
fi

# ── Cleanup the configuration we created ─────────────────────────────────────
if [ "$created_config" = "1" ]; then
    api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null
fi

finish_suite "Miscellaneous API"
exit $?
