#!/bin/bash
# =============================================================================
# Brute-force / HTTP 429 rate-limit suite — REAL enforcement, non-loopback.
# =============================================================================
#
# Every other suite runs against a stack with TESTING_MODE=true, which makes
# RateLimitMiddleware short-circuit (Src/wiregate/.../SecurityMiddleware.py).
# This suite instead runs against a DEDICATED stack brought up with
# docker-compose.ratelimit.yml (TESTING_MODE=false), and drives requests FROM
# THE test-client SIDECAR (a non-loopback compose IP, 10.2.0.10) because the
# middleware also bypasses loopback + the Docker-desktop bridge
# (127.0.0.1 / ::1 / 192.168.65.1).  Only that combination exercises real
# throttling, so this is the one suite that proves brute-force protection works.
#
# It asserts, against the unauthenticated /api/authenticate brute-force path:
#   1. HTTP 429 is returned once the per-IP threshold is exceeded,
#   2. the 429 body carries a `retry_after` and a `limit`,
#   3. GET /api/rate-limit-status reflects a non-zero request count for the IP
#      (requires the Redis-backed scale stack — the job runs DASHBOARD_TYPE=scale),
#   4. the limiter RECOVERS: after the window elapses, /api/authenticate no
#      longer returns 429.
#
# Requests are issued with the container's own python3 (stdlib urllib) so no
# curl/wget dependency in the sidecar is assumed.
# =============================================================================
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "ratelimit"

echo "=========================================="
echo "Brute-force / 429 Rate-Limit Tests (real enforcement)"
echo "=========================================="
echo ""

# Internal compose address of the dashboard as seen from the sidecar.
RL_TARGET="${WG_RL_TARGET:-https://${WIREGATE_CONTAINER}:6060}"
# Attempts to make before giving up looking for a 429 (threshold is 10/300s for
# a fresh IP, or 20/300s after a recent session expiration — 25 covers both).
RL_MAX_ATTEMPTS="${WG_RL_MAX_ATTEMPTS:-25}"
# Cap for the recovery wait so a job never hangs indefinitely.
RL_RECOVERY_MAX="${WG_RL_RECOVERY_MAX:-330}"

# ── Preconditions: the client sidecar must be up ─────────────────────────────
if ! client_running; then
    if [ -n "${CI:-}" ]; then
        test_fail "Rate-limit brute-force suite" \
            "${WG_TEST_CLIENT} sidecar not running under CI — cannot source non-loopback requests"
    else
        test_skip "Rate-limit brute-force suite" "${WG_TEST_CLIENT} sidecar not running"
    fi
    finish_suite "Brute-force / 429 Rate-Limit"
    exit $?
fi
if ! container_exec "command -v python3 >/dev/null 2>&1" && \
   ! docker exec -u root "$WG_TEST_CLIENT" sh -c "command -v python3 >/dev/null 2>&1"; then
    test_fail "Rate-limit brute-force suite" "python3 not available in ${WG_TEST_CLIENT} sidecar"
    finish_suite "Brute-force / 429 Rate-Limit"
    exit $?
fi

# ── Install a tiny stdlib HTTP client inside the sidecar ─────────────────────
# Prints the HTTP status on line 1, then the raw body.  Ignores TLS validation
# (self-signed dashboard cert), mirroring the host suites' `curl -k`.
docker exec -i -u root "$WG_TEST_CLIENT" sh -c 'cat > /tmp/rlclient.py' <<'PY'
import ssl, sys, urllib.request, urllib.error

method = sys.argv[1]
url = sys.argv[2]
data = sys.argv[3].encode() if len(sys.argv) > 3 and sys.argv[3] else None

ctx = ssl.create_default_context()
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE

req = urllib.request.Request(
    url, data=data, headers={"Content-Type": "application/json"}, method=method
)
try:
    resp = urllib.request.urlopen(req, context=ctx, timeout=15)
    code = resp.status
    body = resp.read().decode("utf-8", "replace")
except urllib.error.HTTPError as exc:
    code = exc.code
    body = exc.read().decode("utf-8", "replace")
except Exception as exc:  # connection refused / TLS / DNS
    code = "000"
    body = str(exc)

print(code)
sys.stdout.write(body)
PY

# rl_call METHOD URL [JSON] — run the sidecar client; sets RL_STATUS + RL_BODY.
RL_STATUS=""
RL_BODY=""
rl_call() {
    local method="$1" endpoint="$2" data="${3:-}"
    local out
    out=$(docker exec -u root "$WG_TEST_CLIENT" \
        python3 /tmp/rlclient.py "$method" "${RL_TARGET}${endpoint}" "$data" 2>/dev/null || echo "000")
    RL_STATUS=$(printf '%s' "$out" | head -n1)
    RL_BODY=$(printf '%s' "$out" | sed '1d')
    _log ""
    _log "── sidecar ${method} ${endpoint}"
    _log "  < HTTP ${RL_STATUS}"
    _log "  < body: ${RL_BODY:0:400}"
}

# ── Reachability from the sidecar (non-loopback path) ────────────────────────
rl_call GET "/api/health"
if [ "$RL_STATUS" = "200" ]; then
    test_pass "Dashboard reachable from ${WG_TEST_CLIENT} sidecar (non-loopback)"
else
    test_fail "Dashboard reachable from ${WG_TEST_CLIENT} sidecar (non-loopback)" \
        "GET /api/health from sidecar returned HTTP ${RL_STATUS}; body: ${RL_BODY:0:200}"
    finish_suite "Brute-force / 429 Rate-Limit"
    exit $?
fi

# ── Hammer /api/authenticate with bad credentials until throttled ────────────
echo "--- Hammering /api/authenticate with bad credentials (max ${RL_MAX_ATTEMPTS}) ---"
GOT_429=0
FIRST_429_AT=0
RETRY_AFTER=""
LIMIT_FIELD=""
attempt=0
while [ "$attempt" -lt "$RL_MAX_ATTEMPTS" ]; do
    attempt=$((attempt + 1))
    rl_call POST "/api/authenticate" "{\"username\":\"attacker\",\"password\":\"wrong-${attempt}-${RANDOM}\"}"
    echo "  attempt ${attempt}: HTTP ${RL_STATUS}"
    if [ "$RL_STATUS" = "429" ]; then
        GOT_429=1
        FIRST_429_AT="$attempt"
        RETRY_AFTER=$(json_field "retry_after" "$RL_BODY")
        LIMIT_FIELD=$(json_field "limit" "$RL_BODY")
        break
    fi
done

if [ "$GOT_429" = "1" ]; then
    test_pass "HTTP 429 returned after ${FIRST_429_AT} bad-credential attempts"
else
    test_fail "HTTP 429 after brute-force attempts" \
        "no 429 within ${RL_MAX_ATTEMPTS} attempts — is TESTING_MODE still true, or the source IP being bypassed?"
    finish_suite "Brute-force / 429 Rate-Limit"
    exit $?
fi

# ── 429 body carries retry_after + limit ─────────────────────────────────────
if [ -n "$RETRY_AFTER" ]; then
    test_pass "429 response includes retry_after (=${RETRY_AFTER})"
else
    test_fail "429 response includes retry_after" "retry_after missing in 429 body: ${RL_BODY:0:200}"
fi
if [ -n "$LIMIT_FIELD" ]; then
    test_pass "429 response includes limit (=${LIMIT_FIELD})"
else
    test_fail "429 response includes limit" "limit missing in 429 body: ${RL_BODY:0:200}"
fi
# The message should name the rate limit.
if body_contains "Rate limit exceeded" "$RL_BODY"; then
    test_pass "429 message states 'Rate limit exceeded'"
else
    test_fail "429 message states 'Rate limit exceeded'" "unexpected message: ${RL_BODY:0:200}"
fi

# ── /api/rate-limit-status reflects the throttled IP ─────────────────────────
rl_call GET "/api/rate-limit-status"
if [ "$RL_STATUS" = "200" ]; then
    rl_state=$(json_field "status" "$RL_BODY")
    current=$(json_field "current_requests" "$RL_BODY")
    if [ "$rl_state" = "active" ]; then
        if [ -n "$current" ] && [ "${current%.*}" -gt 0 ] 2>/dev/null; then
            test_pass "/api/rate-limit-status reports current_requests=${current} for the sidecar IP"
        else
            test_fail "/api/rate-limit-status reflects the throttled IP" \
                "status active but current_requests='${current}'; body: ${RL_BODY:0:200}"
        fi
    elif [ "$rl_state" = "disabled" ]; then
        # No Redis backend (simple/SQLite).  The dedicated job runs scale mode,
        # so a disabled backend here is a misconfiguration under CI.
        if [ -n "${CI:-}" ]; then
            test_fail "/api/rate-limit-status reflects the throttled IP" \
                "status=disabled — expected the Redis-backed scale stack (DASHBOARD_TYPE=scale)"
        else
            test_skip "/api/rate-limit-status reflects the throttled IP" \
                "rate-limit status backend disabled (no Redis — run scale mode)"
        fi
    else
        test_fail "/api/rate-limit-status reflects the throttled IP" \
            "unexpected status='${rl_state}'; body: ${RL_BODY:0:200}"
    fi
else
    test_fail "/api/rate-limit-status reachable" "HTTP ${RL_STATUS}; body: ${RL_BODY:0:200}"
fi

# ── Recovery after the window ────────────────────────────────────────────────
if [ "${WG_RL_SKIP_RECOVERY:-0}" = "1" ]; then
    test_skip "Rate limit recovers after the window" "WG_RL_SKIP_RECOVERY=1"
else
    # Wait retry_after (+buffer), capped, then a fresh authenticate must NOT 429.
    wait_s="${RETRY_AFTER:-300}"
    case "$wait_s" in
        ''|*[!0-9]*) wait_s=300 ;;
    esac
    wait_s=$((wait_s + 5))
    [ "$wait_s" -gt "$RL_RECOVERY_MAX" ] && wait_s="$RL_RECOVERY_MAX"
    echo "--- Waiting ${wait_s}s for the rate-limit window to elapse, then retrying ---"
    sleep "$wait_s"

    recovered=0
    for _ in 1 2 3; do
        rl_call POST "/api/authenticate" "{\"username\":\"attacker\",\"password\":\"still-wrong-${RANDOM}\"}"
        if [ "$RL_STATUS" != "429" ]; then
            recovered=1
            break
        fi
        sleep 5
    done
    if [ "$recovered" = "1" ]; then
        test_pass "Rate limit recovers after the window (post-wait authenticate → HTTP ${RL_STATUS}, not 429)"
    else
        test_fail "Rate limit recovers after the window" \
            "still 429 after waiting ${wait_s}s (retry_after was ${RETRY_AFTER})"
    fi
fi

finish_suite "Brute-force / 429 Rate-Limit"
exit $?
