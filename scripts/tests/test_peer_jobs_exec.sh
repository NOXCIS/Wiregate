#!/bin/bash
# Peer Schedule Jobs — end-to-end EXECUTION tests (jq-free, logged, strict)
#
# Unlike test_peer_jobs.sh (which tests the save/delete/logs HTTP surface), this
# suite exercises the INTERNAL job logic in PeerJobs.runJob — compare operators,
# the restrict/delete actions, weekly scheduling, and job auto-removal — exactly
# as it runs in production.  No mocks: jobs are created through the real API and
# the real background scheduler (dashboard.py peerJobScheduleBackgroundThread,
# which calls AllPeerJobs.runJob() every 15s inside the live container) executes
# them.  The resulting state changes are then observed through the API.
#
# Because the scheduler ticks on a timer, the assertions poll for the expected
# effect (peer deleted / restricted / unrestricted) rather than checking once.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "peer_jobs_exec"

# How long to wait for the 15s scheduler to pick a job up and apply its effect.
JOB_WAIT="${WG_JOB_EXEC_TIMEOUT:-90}"

# ── Configuration / peer helpers ─────────────────────────────────────────────
# Create an isolated config; echoes the config name (empty on failure).
make_config() {
    local name="EXEC_$1_$(date +%s | cut -c6-)"
    local octet=$(( (RANDOM % 250) + 1 ))
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${name}\",\"Address\":\"10.${octet}.0.1/24\",\"ListenPort\":$(( 53000 + (RANDOM % 900) )),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}" >/dev/null
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        sleep 1
        printf '%s' "$name"
    fi
}

del_config() { [ -n "$1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"$1\"}" >/dev/null; }

# Add one peer to a config and echo its id (resolved from the ACTIVE peer list
# only, so a previously-restricted peer in the same config can't be mistaken for
# the freshly added one).
add_peer() {
    local cfg="$1" id=""
    api POST "/api/addPeers/${cfg}" '{"bulkAdd":true,"bulkAddAmount":1,"preshared_key_bulkAdd":false}' >/dev/null
    for _ in 1 2 3 4 5 6; do
        sleep 1
        api GET "/api/getWireguardConfigurationInfo?configurationName=${cfg}"
        id=$(json_field_last "id" "${HTTP_BODY%%configurationRestrictedPeers*}")
        [ -n "$id" ] && break
    done
    printf '%s' "$id"
}

save_job() { api POST "/api/savePeerScheduleJob/" "{\"Job\":$1}"; }

# URL-encode peer ids (they contain /, +, =) for query strings.
urlencode() {
    printf '%s' "$1" | python3 -c "import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.read()), end='')" 2>/dev/null || printf '%s' "$1"
}

# ── State predicates (split the body on the restricted-peers key) ────────────
peer_active() {     # cfg pid
    api GET "/api/getWireguardConfigurationInfo?configurationName=$1"
    printf '%s' "${HTTP_BODY%%configurationRestrictedPeers*}" | grep -qF -- "$2"
}
peer_restricted() { # cfg pid
    api GET "/api/getWireguardConfigurationInfo?configurationName=$1"
    printf '%s' "${HTTP_BODY#*configurationRestrictedPeers}" | grep -qF -- "$2"
}
peer_exists() {     # cfg pid
    api GET "/api/getWireguardConfigurationInfo?configurationName=$1"
    printf '%s' "$HTTP_BODY" | grep -qF -- "$2"
}
peer_gone() { ! peer_exists "$1" "$2"; }
job_present() {     # cfg jobid
    api GET "/api/getWireguardConfigurationInfo?configurationName=$1"
    printf '%s' "$HTTP_BODY" | grep -qF -- "$2"
}
job_absent() { ! job_present "$1" "$2"; }

# poll TIMEOUT PREDICATE ARGS… — true once PREDICATE succeeds, false on timeout.
poll() {
    local timeout="$1"; shift
    local waited=0
    while [ "$waited" -lt "$timeout" ]; do
        if "$@"; then return 0; fi
        sleep 3; waited=$((waited + 3))
    done
    return 1
}

echo "=========================================="
echo "Peer Schedule Jobs Execution Tests"
echo "=========================================="
echo "(driven by the live runJob scheduler; effect timeout ${JOB_WAIT}s)"
echo ""

ensure_session || exit 1
echo ""

# Track configs we create so we always tear them down.
CREATED_CONFIGS=()
cleanup_all() { for c in "${CREATED_CONFIGS[@]:-}"; do del_config "$c"; done; }
trap cleanup_all EXIT

# Shared config for the state-only tests (delete / no-action / data-usage).
SCFG="$(make_config S)"
if [ -z "$SCFG" ]; then
    test_skip "All execution tests" "could not create isolated config ($(_ctx))"
    finish_suite "Peer Schedule Jobs Execution"
    exit $?
fi
CREATED_CONFIGS+=("$SCFG")
echo "Shared config: $SCFG"
echo ""

# =============================================================================
# T1 — date job, operator lst, far-future value, action=delete
#      now < 2099 → condition TRUE → peer deleted by the scheduler.
# =============================================================================
echo "── Scheduled delete (date lst → delete action) ──────────────────────────"
p1="$(add_peer "$SCFG")"
if [ -n "$p1" ]; then
    save_job "{\"Configuration\":\"${SCFG}\",\"Peer\":\"${p1}\",\"Field\":\"date\",\"Operator\":\"lst\",\"Action\":\"delete\",\"Value\":\"2099-12-31 23:59:59\"}"
    if assert_ok "Create scheduled delete job"; then
        if poll "$JOB_WAIT" peer_gone "$SCFG" "$p1"; then
            test_pass "Scheduler deleted the peer (date lst → delete)"
        else
            test_fail "Scheduler deleted the peer (date lst → delete)" "peer still present after ${JOB_WAIT}s"
        fi
    fi
else
    test_skip "Scheduled delete" "could not add peer"
fi
echo ""

# =============================================================================
# T3 — date job, operator lgt, far-future value, action=restrict
#      now > 2099 → condition FALSE → no action; peer stays active, job kept.
# =============================================================================
echo "── Condition not met (date lgt future → no action, job retained) ────────"
p3="$(add_peer "$SCFG")"
if [ -n "$p3" ]; then
    save_job "{\"Configuration\":\"${SCFG}\",\"Peer\":\"${p3}\",\"Field\":\"date\",\"Operator\":\"lgt\",\"Action\":\"restrict\",\"Value\":\"2099-12-31 23:59:59\"}"
    if assert_ok "Create non-triggering job"; then
        # Give the scheduler a couple of ticks, then confirm nothing happened.
        sleep $(( JOB_WAIT < 35 ? JOB_WAIT : 35 ))
        if peer_active "$SCFG" "$p3" && ! peer_restricted "$SCFG" "$p3"; then
            test_pass "Peer untouched while condition is false"
        else
            test_fail "Peer untouched while condition is false" "peer state changed unexpectedly ($(_ctx))"
        fi
    fi
else
    test_skip "Condition not met" "could not add peer"
fi
echo ""

# =============================================================================
# T4 — data-usage job: total_data, operator lst, huge threshold, action=restrict
#      fresh peer has 0 bytes; 0 < huge → condition TRUE → peer restricted.
# =============================================================================
echo "── Data-usage trigger (total_data lst → restrict action) ────────────────"
p4="$(add_peer "$SCFG")"
if [ -n "$p4" ]; then
    save_job "{\"Configuration\":\"${SCFG}\",\"Peer\":\"${p4}\",\"Field\":\"total_data\",\"Operator\":\"lst\",\"Action\":\"restrict\",\"Value\":\"999999999999\"}"
    if assert_ok "Create data-usage restrict job"; then
        if poll "$JOB_WAIT" peer_restricted "$SCFG" "$p4"; then
            test_pass "Scheduler restricted the peer (total_data lst → restrict)"
        else
            test_fail "Scheduler restricted the peer (total_data lst → restrict)" "peer not restricted after ${JOB_WAIT}s"
        fi
    fi
else
    test_skip "Data-usage trigger" "could not add peer"
fi
echo ""

# =============================================================================
# T2 — date job, operator lgt, past value, action=restrict (dedicated config)
#      now > 2000 → condition TRUE → peer restricted AND the completed
#      non-weekly job is auto-removed by runJob.
# =============================================================================
echo "── Scheduled restrict + job auto-removal (date lgt past → restrict) ──────"
RCFG="$(make_config R)"
if [ -n "$RCFG" ]; then
    CREATED_CONFIGS+=("$RCFG")
    p2="$(add_peer "$RCFG")"
    if [ -n "$p2" ]; then
        save_job "{\"Configuration\":\"${RCFG}\",\"Peer\":\"${p2}\",\"Field\":\"date\",\"Operator\":\"lgt\",\"Action\":\"restrict\",\"Value\":\"2000-01-01 00:00:00\"}"
        if assert_ok "Create scheduled restrict job"; then
            # Capture the server-generated JobID before the scheduler removes it.
            api GET "/api/getWireguardConfigurationInfo?configurationName=${RCFG}"
            r_job_id=$(json_field "JobID")
            if poll "$JOB_WAIT" peer_restricted "$RCFG" "$p2"; then
                test_pass "Scheduler restricted the peer (date lgt → restrict)"
            else
                test_fail "Scheduler restricted the peer (date lgt → restrict)" "peer not restricted after ${JOB_WAIT}s"
            fi
            if [ -n "$r_job_id" ]; then
                if poll "$JOB_WAIT" job_absent "$RCFG" "$r_job_id"; then
                    test_pass "Completed non-weekly job auto-removed"
                else
                    test_fail "Completed non-weekly job auto-removed" "JobID ${r_job_id} still present after ${JOB_WAIT}s"
                fi
            else
                test_skip "Completed non-weekly job auto-removed" "could not capture JobID"
            fi
        fi
    else
        test_skip "Scheduled restrict" "could not add peer"
        test_skip "Completed non-weekly job auto-removed" "could not add peer"
    fi
else
    test_skip "Scheduled restrict" "could not create dedicated config"
    test_skip "Completed non-weekly job auto-removed" "could not create dedicated config"
fi
echo ""

# =============================================================================
# T5 — weekly schedule (dedicated config): restrict while the schedule covers
#      "now", then unrestrict after the schedule is moved to another day.
# =============================================================================
echo "── Weekly schedule restrict then unrestrict ─────────────────────────────"
WCFG="$(make_config W)"
if [ -n "$WCFG" ]; then
    CREATED_CONFIGS+=("$WCFG")
    pw="$(add_peer "$WCFG")"
    if [ -n "$pw" ]; then
        # PeerJobs uses Python weekday(): Mon=0 … Sun=6.  date +%u gives Mon=1 … Sun=7.
        today=$(( $(date +%u) - 1 ))
        other=$(( (today + 3) % 7 ))
        # Full-day window guarantees the current HH:MM falls inside it.
        save_job "{\"Configuration\":\"${WCFG}\",\"Peer\":\"${pw}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"${today}:00:00-23:59\"}"
        if assert_ok "Create weekly job covering today"; then
            api GET "/api/getWireguardConfigurationInfo?configurationName=${WCFG}"
            w_job_id=$(json_field "JobID")

            if poll "$JOB_WAIT" peer_restricted "$WCFG" "$pw"; then
                test_pass "Weekly schedule restricted the peer (today in window)"
            else
                test_fail "Weekly schedule restricted the peer (today in window)" "peer not restricted after ${JOB_WAIT}s"
            fi

            # Move the schedule to a different day; the peer should be released.
            if [ -n "$w_job_id" ]; then
                save_job "{\"JobID\":\"${w_job_id}\",\"CreationDate\":\"2024-01-01 00:00:00\",\"Configuration\":\"${WCFG}\",\"Peer\":\"${pw}\",\"Field\":\"weekly\",\"Action\":\"restrict\",\"Value\":\"${other}:00:00-23:59\"}"
                if assert_ok "Update weekly job to another day"; then
                    if poll "$JOB_WAIT" peer_active "$WCFG" "$pw"; then
                        test_pass "Weekly schedule unrestricted the peer (today out of window)"
                    else
                        test_fail "Weekly schedule unrestricted the peer (today out of window)" "peer still restricted after ${JOB_WAIT}s"
                    fi
                fi
            else
                test_skip "Weekly schedule unrestricted the peer" "could not capture weekly JobID"
            fi
        fi
    else
        test_skip "Weekly schedule restrict/unrestrict" "could not add peer"
    fi
else
    test_skip "Weekly schedule restrict/unrestrict" "could not create dedicated config"
fi
echo ""

# =============================================================================
# T6 — date job, operator neq, far-future value, action=delete
#      now != 2099 → condition TRUE → peer deleted (exercises the neq operator
#      driving a delete, where only lst was covered before).
# =============================================================================
echo "── Scheduled delete via neq operator (date neq future → delete) ─────────"
p6="$(add_peer "$SCFG")"
if [ -n "$p6" ]; then
    save_job "{\"Configuration\":\"${SCFG}\",\"Peer\":\"${p6}\",\"Field\":\"date\",\"Operator\":\"neq\",\"Action\":\"delete\",\"Value\":\"2099-12-31 23:59:59\"}"
    if assert_ok "Create neq delete job"; then
        if poll "$JOB_WAIT" peer_gone "$SCFG" "$p6"; then
            test_pass "Scheduler deleted the peer (date neq → delete)"
        else
            test_fail "Scheduler deleted the peer (date neq → delete)" "peer still present after ${JOB_WAIT}s"
        fi
    fi
else
    test_skip "Scheduled delete via neq operator" "could not add peer"
fi
echo ""

# =============================================================================
# T7 — allow action (dedicated config): restrict a peer via the API, then a
#      total_data job with action=allow releases it once its (trivially true)
#      condition fires.  `allow` is the UI's default action but had no
#      non-weekly handler until this run, so this is the first real coverage.
# =============================================================================
echo "── Scheduled allow (total_data lst → allow releases restricted peer) ────"
ACFG="$(make_config A)"
if [ -n "$ACFG" ]; then
    CREATED_CONFIGS+=("$ACFG")
    pa="$(add_peer "$ACFG")"
    if [ -n "$pa" ]; then
        api POST "/api/restrictPeers/${ACFG}" "{\"peers\":[\"${pa}\"]}" >/dev/null
        sleep 1
        if poll 20 peer_restricted "$ACFG" "$pa"; then
            save_job "{\"Configuration\":\"${ACFG}\",\"Peer\":\"${pa}\",\"Field\":\"total_data\",\"Operator\":\"lst\",\"Action\":\"allow\",\"Value\":\"999999999999\"}"
            if assert_ok "Create allow job"; then
                if poll "$JOB_WAIT" peer_active "$ACFG" "$pa"; then
                    test_pass "Scheduler allowed (unrestricted) the peer (total_data lst → allow)"
                else
                    test_fail "Scheduler allowed (unrestricted) the peer (total_data lst → allow)" "peer still restricted after ${JOB_WAIT}s"
                fi
            fi
        else
            test_skip "Scheduled allow" "could not restrict peer to set up the test"
        fi
    else
        test_skip "Scheduled allow" "could not add peer"
    fi
else
    test_skip "Scheduled allow" "could not create dedicated config"
fi
echo ""

# =============================================================================
# T8 — rate_limit action (dedicated config): a total_data job whose JSON Value
#      carries the threshold + upload/download rates applies a real traffic-weir
#      limit, verified through GET /api/get_peer_rate_limit.  Skips (not fails)
#      when the traffic-weir binary is absent, mirroring test_peers.sh.
# =============================================================================
echo "── Scheduled rate limit (total_data lst → rate_limit) ───────────────────"
weir_available=0
if check_container && container_exec "[ -x /WireGate/traffic-weir ]"; then
    weir_available=1
fi
if [ "$weir_available" = "0" ]; then
    test_skip "Scheduled rate limit" "traffic-weir binary not present in container"
else
    RLCFG="$(make_config RL)"
    if [ -n "$RLCFG" ]; then
        CREATED_CONFIGS+=("$RLCFG")
        prl="$(add_peer "$RLCFG")"
        if [ -n "$prl" ]; then
            # Value is a JSON string holding the threshold (for the comparison)
            # plus the rates to apply; 0 bytes used < huge threshold → fires.
            save_job "{\"Configuration\":\"${RLCFG}\",\"Peer\":\"${prl}\",\"Field\":\"total_data\",\"Operator\":\"lst\",\"Action\":\"rate_limit\",\"Value\":\"{\\\"threshold\\\":999999999999,\\\"upload_rate\\\":5,\\\"download_rate\\\":10}\"}"
            if assert_ok "Create rate_limit job"; then
                rl_applied() {
                    api GET "/api/get_peer_rate_limit?interface=$1&peer_key=$(urlencode "$2")"
                    local u; u=$(json_field "upload_rate")
                    [ "$u" = "5" ] || [ "$u" = "5.0" ]
                }
                if poll "$JOB_WAIT" rl_applied "$RLCFG" "$prl"; then
                    api GET "/api/get_peer_rate_limit?interface=${RLCFG}&peer_key=$(urlencode "$prl")"
                    down=$(json_field "download_rate")
                    if [ "$down" = "10" ] || [ "$down" = "10.0" ]; then
                        test_pass "Scheduler applied the rate limit (upload=5, download=10)"
                    else
                        test_fail "Scheduler applied the rate limit (upload=5, download=10)" "download_rate=${down}"
                    fi
                else
                    test_fail "Scheduler applied the rate limit" "rate limit not applied after ${JOB_WAIT}s ($(_ctx))"
                fi
            fi
        else
            test_skip "Scheduled rate limit" "could not add peer"
        fi
    else
        test_skip "Scheduled rate limit" "could not create dedicated config"
    fi
fi
echo ""

# =============================================================================
# T9 — rename a configuration that has a (non-triggering) job attached, then
#      confirm the job survives under the new configuration name.  This drives
#      updateJobConfigurationName with a pre-existing job, which the rename test
#      in test_configs.sh never did.
# =============================================================================
echo "── Rename config carries its peer jobs (updateJobConfigurationName) ─────"
NCFG="$(make_config N)"
if [ -n "$NCFG" ]; then
    CREATED_CONFIGS+=("$NCFG")
    pn="$(add_peer "$NCFG")"
    if [ -n "$pn" ]; then
        # Non-triggering job (condition false) so it persists through the rename.
        save_job "{\"Configuration\":\"${NCFG}\",\"Peer\":\"${pn}\",\"Field\":\"date\",\"Operator\":\"lgt\",\"Action\":\"restrict\",\"Value\":\"2099-12-31 23:59:59\"}"
        if assert_ok "Create persistent job before rename"; then
            api GET "/api/getWireguardConfigurationInfo?configurationName=${NCFG}"
            n_job_id=$(json_field "JobID")
            NCFG2="${NCFG}R"
            api POST "/api/renameConfiguration" "{\"Name\":\"${NCFG}\",\"NewConfigurationName\":\"${NCFG2}\"}"
            if assert_ok "Rename configuration with a job attached"; then
                CREATED_CONFIGS+=("$NCFG2")
                sleep 2
                if [ -n "$n_job_id" ]; then
                    if poll 30 job_present "$NCFG2" "$n_job_id"; then
                        test_pass "Job carried over to the renamed configuration"
                    else
                        test_fail "Job carried over to the renamed configuration" "JobID ${n_job_id} not found under ${NCFG2}"
                    fi
                else
                    # Fall back to confirming the peer still owns a job after rename.
                    api GET "/api/getWireguardConfigurationInfo?configurationName=${NCFG2}"
                    if body_contains "JobID"; then
                        test_pass "Job carried over to the renamed configuration"
                else
                    test_fail "Job carried over to the renamed configuration" "no JobID under ${NCFG2}"
                    fi
                fi
            fi
        fi
    else
        test_skip "Rename config carries its peer jobs" "could not add peer"
    fi
else
    test_skip "Rename config carries its peer jobs" "could not create dedicated config"
fi
echo ""

# Configs (and their peers/jobs) are torn down by the EXIT trap.
finish_suite "Peer Schedule Jobs Execution"
exit $?
