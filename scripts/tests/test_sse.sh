#!/bin/bash
# Server-Sent Events: config-status-stream tests (jq-free, logged, strict)
#
# /api/config-status-stream is an infinite text/event-stream that emits the live
# status of every configuration roughly ten times a second.  The shared api()
# helper expects a request that completes, so this suite issues a bespoke,
# time-boxed curl against the LIVE dashboard, captures the first few seconds of
# the real stream, and asserts the media type, the SSE framing, and that an
# isolated config we just created actually shows up in the streamed payload.
# No mocked SSE client — this reads the genuine stream off the running server.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "sse"

# How long to sample the infinite stream before tearing the curl down.
SSE_SAMPLE_SECONDS="${WG_SSE_SAMPLE_SECONDS:-4}"

echo "=========================================="
echo "SSE config-status-stream Tests"
echo "=========================================="
echo ""

ensure_session || exit 1
echo ""

# ── Isolated config so we can prove the stream reflects real live state ──────
cfg="TSSE_$(date +%s | cut -c6-)"
created=0
attempt=0
while [ "$attempt" -lt 8 ]; do
    octet=$(( 100 + (RANDOM % 140) ))
    api GET "/api/getConfigurations" >/dev/null
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${cfg}\",\"Address\":\"10.${octet}.0.1/24\",\"ListenPort\":$(test_pick_free_listen_port 63700 63799),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        created=1
        break
    fi
    attempt=$((attempt + 1))
    sleep 1
done
if [ "$created" = "1" ]; then
    sleep 1
    echo "Created isolated config: $cfg"
else
    echo "Warning: could not create isolated config; will not assert it in the stream ($(_ctx))"
fi
cleanup() { [ "$created" = "1" ] && api POST "/api/deleteConfiguration" "{\"Name\":\"${cfg}\"}" >/dev/null 2>&1; }
trap cleanup EXIT
echo ""

# ── Sample the live stream ───────────────────────────────────────────────────
hdr_file=$(mktemp /tmp/wiregate_sse_hdr.XXXXXX)
body_file=$(mktemp /tmp/wiregate_sse_body.XXXXXX)

# curl exits 28 when --max-time fires on the never-ending stream; that is the
# expected, healthy outcome, so the non-zero exit is swallowed deliberately.
curl "${CURL_BASE_OPTS[@]}" -b "$COOKIE_FILE" \
    -H "Content-Type: application/json" \
    --no-buffer --max-time "$SSE_SAMPLE_SECONDS" \
    -D "$hdr_file" -o "$body_file" \
    "${TEST_APP_URL}/api/config-status-stream" >/dev/null 2>>"$API_LOG" || true

sse_headers=$(cat "$hdr_file" 2>/dev/null || echo "")
sse_body=$(cat "$body_file" 2>/dev/null || echo "")
rm -f "$hdr_file" "$body_file"

{
    echo ""
    echo "──── SSE sample (${SSE_SAMPLE_SECONDS}s) GET /api/config-status-stream"
    echo "RESPONSE HEADERS:"
    printf '%s\n' "$sse_headers" | sed 's/^/  < /'
    echo "RESPONSE BODY (first 400 chars):"
    printf '%s\n' "${sse_body:0:400}" | sed 's/^/  < /'
} >> "$API_LOG"

# ── Assertions ───────────────────────────────────────────────────────────────
if printf '%s' "$sse_headers" | grep -qi "text/event-stream"; then
    test_pass "Stream advertises text/event-stream media type"
else
    test_fail "Stream advertises text/event-stream media type" \
        "Content-Type not text/event-stream; headers: ${sse_headers:0:200}"
fi

if printf '%s' "$sse_body" | grep -q "^data:"; then
    test_pass "Stream emits SSE data frames"
else
    test_fail "Stream emits SSE data frames" "no 'data:' line in ${SSE_SAMPLE_SECONDS}s sample"
fi

# Each frame is `data: {json}` — confirm we received a JSON object payload.
if printf '%s' "$sse_body" | grep -Eq '^data:[[:space:]]*\{'; then
    test_pass "SSE frame carries a JSON status object"
else
    test_fail "SSE frame carries a JSON status object" "no JSON object after 'data:'"
fi

if [ "$created" = "1" ]; then
    if printf '%s' "$sse_body" | grep -qF -- "\"${cfg}\""; then
        test_pass "Stream reflects the freshly created configuration"
    else
        test_fail "Stream reflects the freshly created configuration" \
            "config ${cfg} not found in the streamed status payload"
    fi
else
    test_skip "Stream reflects the freshly created configuration" "isolated config not created"
fi

finish_suite "SSE config-status-stream"
exit $?
