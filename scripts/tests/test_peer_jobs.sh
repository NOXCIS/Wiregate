#!/bin/bash
# Peer Schedule Jobs API tests (jq-free, logged, strict)
#
# Exercises the three peer-jobs HTTP endpoints exactly as they ship:
#   POST /api/savePeerScheduleJob/        (create + update + full validation)
#   POST /api/deletePeerScheduleJob/      (delete + validation)
#   GET  /api/getPeerScheduleJobLogs/{cfg}
#
# There is no "list jobs" endpoint: a saved job's server-generated JobID and its
# fields are read back from the peer's `jobs` array in getWireguardConfigurationInfo.
#
# Like test_peers.sh, this suite always creates and tears down its OWN isolated
# configuration + peer, never reusing shared defaults.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "peer_jobs"

cleanup() { [ "$created_config" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null 2>&1; }
trap cleanup EXIT

# Fetch the most recently added peer id for a configuration via the API.
last_peer_id() {
    local cfg="$1"
    api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
    json_field_last "id"
}

# Fetch the peer's first JobID from the configuration info.  Our isolated config
# has a single peer, so its jobs array is unambiguous.
job_id_for_peer() {
    api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
    json_field "JobID"
}

# Poll getWireguardConfigurationInfo until NEEDLE appears (or vanishes).
# Under parallel hammer, a single 1s sleep is not enough for read-after-write.
wait_config_info_contains() {
    local needle="$1" tries="${2:-10}" i
    for i in $(seq 1 "$tries"); do
        api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
        body_contains "$needle" && return 0
        sleep 1
    done
    return 1
}

wait_config_info_absent() {
    local needle="$1" tries="${2:-10}" i
    for i in $(seq 1 "$tries"); do
        api GET "/api/getWireguardConfigurationInfo?configurationName=${test_config_name}"
        body_contains "$needle" || return 0
        sleep 1
    done
    return 1
}

echo "=========================================="
echo "Peer Schedule Jobs API Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Always create our own isolated configuration ─────────────────────────────
created_config=0
test_config_name="TPJ_$(date +%s | cut -c6-)"
random_octet=$(test_random_subnet_octet)
api GET "/api/getConfigurations" >/dev/null
api POST "/api/addConfiguration" \
    "{\"ConfigurationName\":\"${test_config_name}\",\"Address\":\"10.${random_octet}.0.1/24\",\"ListenPort\":$(test_pick_free_listen_port 63300 63399),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
    created_config=1
    sleep 1
    echo "Created isolated config: $test_config_name"
else
    test_skip "All peer-job tests" "could not create isolated test configuration ($(_ctx))"
    finish_suite "Peer Schedule Jobs API"
    exit $?
fi
echo ""

# ── Add a peer (bulkAdd generates keys for us) ───────────────────────────────
api POST "/api/addPeers/${test_config_name}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}'
if ! assert_ok "Add peer for job tests"; then
    test_skip "All peer-job tests" "could not add a peer"
    [ "$created_config" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null
    finish_suite "Peer Schedule Jobs API"
    exit $?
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
    test_skip "All peer-job tests" "no peer id resolved"
    [ "$created_config" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null
    finish_suite "Peer Schedule Jobs API"
    exit $?
fi
echo ""

# =============================================================================
# Save validation — every rejection path (status=false)
# =============================================================================
echo "── Save validation (rejections) ─────────────────────────────────────────"

api POST "/api/savePeerScheduleJob/" '{}'
assert_status_false "Reject save with no Job"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"eq\"}}"
assert_status_false "Reject save missing required field (Value)"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"bogus\",\"Action\":\"restrict\",\"Operator\":\"eq\",\"Value\":\"1\"}}"
assert_status_false "Reject save with invalid Field"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"bogus\",\"Operator\":\"eq\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject save with invalid Action"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject non-weekly save missing Operator"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"xyz\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject save with invalid Operator"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"total_data\",\"Action\":\"rate_limit\",\"Operator\":\"lgt\",\"Value\":\"not-json\"}}"
assert_status_false "Reject rate_limit with malformed JSON value"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"total_data\",\"Action\":\"rate_limit\",\"Operator\":\"lgt\",\"Value\":\"{\\\"upload_rate\\\":5}\"}}"
assert_status_false "Reject rate_limit missing download_rate"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"total_data\",\"Action\":\"rate_limit\",\"Operator\":\"lgt\",\"Value\":\"{\\\"upload_rate\\\":-1,\\\"download_rate\\\":10}\"}}"
assert_status_false "Reject rate_limit with negative rate"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"\"}}"
assert_status_false "Reject weekly with empty schedule"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"0:09:00\"}}"
assert_status_false "Reject weekly with bad time-range format"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"7:09:00-10:00\"}}"
assert_status_false "Reject weekly with invalid day number"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"0:10:00-09:00\"}}"
assert_status_false "Reject weekly with end before start"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"0:09:00-10:00,0:11:00-12:00\"}}"
assert_status_false "Reject weekly with duplicate days"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"eq\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject save missing Peer and Configuration"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"NoSuchCfg999\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"eq\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject save for non-existent configuration"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"bogus-peer-id\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"eq\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_status_false "Reject save for non-existent peer"
echo ""

# =============================================================================
# Create + read-back + update (a single date job we track by JobID)
# =============================================================================
echo "── Create, read back, update ─────────────────────────────────────────────"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"lgt\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_ok "Create date job"

if wait_config_info_contains "2099-12-31"; then
    test_pass "Saved date job visible in config info"
else
    test_fail "Saved date job visible in config info" "body does not contain \"2099-12-31\"; $(_ctx)"
fi

tracked_job_id=$(job_id_for_peer)
if [ -n "$tracked_job_id" ]; then
    echo "  Tracking JobID: $tracked_job_id"
    test_pass "Server generated a JobID for the saved job"
else
    test_fail "Server generated a JobID for the saved job" "no JobID read back ($(_ctx))"
fi

# Update the tracked job (same JobID, new Value) and verify it changed.
if [ -n "$tracked_job_id" ]; then
    api POST "/api/savePeerScheduleJob/" \
        "{\"Job\":{\"JobID\":\"${tracked_job_id}\",\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"lgt\",\"Value\":\"2098-01-01 00:00:00\",\"CreationDate\":\"2024-01-01 00:00:00\"}}"
    assert_ok "Update existing job"
    if wait_config_info_contains "2098-01-01"; then
        test_pass "Updated job value visible in config info"
    else
        test_fail "Updated job value visible in config info" "body does not contain \"2098-01-01\"; $(_ctx)"
    fi
else
    test_skip "Update existing job" "no tracked JobID"
    test_skip "Updated job value visible in config info" "no tracked JobID"
fi
echo ""

# =============================================================================
# Job logs (a job exists at this point)
# =============================================================================
echo "── Job logs ──────────────────────────────────────────────────────────────"

api GET "/api/getPeerScheduleJobLogs/NoSuchCfg999"
assert_status_false "Reject logs for non-existent configuration"

api GET "/api/getPeerScheduleJobLogs/${test_config_name}?requestAll=false"
if assert_ok "Get job logs (requestAll=false)"; then
    assert_field_present "Job logs include data array" "data"
fi

api GET "/api/getPeerScheduleJobLogs/${test_config_name}?requestAll=true"
assert_ok "Get job logs (requestAll=true)"

api GET "/api/getPeerScheduleJobLogs/${test_config_name}?requestAll=true"
assert_body_contains "Job creation logged" "Job created"
echo ""

# =============================================================================
# Delete validation — rejection paths
# =============================================================================
echo "── Delete validation (rejections) ───────────────────────────────────────"

api POST "/api/deletePeerScheduleJob/" '{}'
assert_status_false "Reject delete with no Job"

api POST "/api/deletePeerScheduleJob/" "{\"Job\":{\"JobID\":\"${tracked_job_id:-x}\"}}"
assert_status_false "Reject delete missing Peer and Configuration"

api POST "/api/deletePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"NoSuchCfg999\",\"Peer\":\"${peer_id}\",\"JobID\":\"${tracked_job_id:-x}\"}}"
assert_status_false "Reject delete for non-existent configuration"

api POST "/api/deletePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"bogus-peer-id\",\"JobID\":\"${tracked_job_id:-x}\"}}"
assert_status_false "Reject delete for non-existent peer"
echo ""

# =============================================================================
# Delete happy path — and verify removal
# =============================================================================
echo "── Delete ────────────────────────────────────────────────────────────────"

if [ -n "$tracked_job_id" ]; then
    api POST "/api/deletePeerScheduleJob/" \
        "{\"Job\":{\"JobID\":\"${tracked_job_id}\",\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\"}}"
    if assert_ok "Delete tracked job"; then
        if wait_config_info_absent "$tracked_job_id"; then
            test_pass "Deleted job absent from config info"
        else
            test_fail "Deleted job absent from config info" "body unexpectedly contains \"$tracked_job_id\"; $(_ctx)"
        fi
    fi
else
    test_skip "Delete tracked job" "no tracked JobID"
fi
echo ""

# =============================================================================
# Happy-path saves for every field / operator / action variant
# =============================================================================
# These assert the SAVE endpoint accepts each combination; runtime execution is
# covered by test_peer_jobs_exec.sh.  To stay robust against the live runJob
# scheduler (which ticks every ~15s and could otherwise act on a peer mid-suite)
# every job here is non-destructive: the only "delete" action uses a
# non-triggering operator (eq vs a far-future date), and "restrict" leaves the
# peer resolvable via searchPeer.
echo "── Save variants (all field / operator / action types) ──────────────────"

for op in eq neq lgt lst; do
    api POST "/api/savePeerScheduleJob/" \
        "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"restrict\",\"Operator\":\"${op}\",\"Value\":\"2099-12-31 23:59:59\"}}"
    assert_ok "Save date job (operator ${op})"
done

for field in total_data total_receive total_sent; do
    api POST "/api/savePeerScheduleJob/" \
        "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"${field}\",\"Action\":\"restrict\",\"Operator\":\"lgt\",\"Value\":\"999999999999\"}}"
    assert_ok "Save data-usage job (${field})"
done

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"0:09:00-17:00,3:08:00-12:00\"}}"
assert_ok "Save weekly schedule job"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"total_data\",\"Action\":\"rate_limit\",\"Operator\":\"lgt\",\"Value\":\"{\\\"upload_rate\\\":5,\\\"download_rate\\\":10,\\\"threshold\\\":999999999999}\"}}"
assert_ok "Save rate_limit job"

api POST "/api/savePeerScheduleJob/" \
    "{\"Job\":{\"Configuration\":\"${test_config_name}\",\"Peer\":\"${peer_id}\",\"Field\":\"date\",\"Action\":\"delete\",\"Operator\":\"eq\",\"Value\":\"2099-12-31 23:59:59\"}}"
assert_ok "Save delete-action job"
echo ""

# ── Cleanup the configuration we created (removes its peers + jobs) ──────────
if [ "$created_config" = "1" ]; then
    api POST "/api/deleteConfiguration" "{\"Name\":\"${test_config_name}\"}" >/dev/null
fi

finish_suite "Peer Schedule Jobs API"
exit $?
