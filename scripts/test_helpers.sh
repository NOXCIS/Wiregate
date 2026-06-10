#!/bin/bash
# =============================================================================
# WireGate API test library  (jq-free)
# =============================================================================
#
# Design goals (replaces the previous jq-based helpers):
#
#   1. Hermetic environment — the harness owns the WireGate container lifecycle
#      (wiregate_up / wiregate_wait_healthy / wiregate_down).  Tests always run
#      against a known-good, freshly-booted instance, never "whatever is on
#      localhost".
#
#   2. No jq — every API call is issued with raw curl.  Responses are inspected
#      with HTTP status codes plus grep/sed string checks on the raw body.  This
#      removes the host dependency on jq and, more importantly, stops jq's
#      `// false` / `2>/dev/null` defaults from silently turning 500s and
#      malformed bodies into "passes".
#
#   3. Full request/response logging — every exchange (method, URL, request
#      headers, request body, response status, response headers, response body)
#      is appended to a per-suite log under test-results/logs/<suite>.log so a
#      failure can be diagnosed from a durable artifact, not guesswork.
#
#   4. Strict assertions — helpers assert exact expected behavior.  The old
#      "status=true OR status=false both pass" anti-pattern is gone.
#
# Sourced by every scripts/tests/test_*.sh suite and by the canonical runner.
# =============================================================================

# ── Resolve paths ───────────────────────────────────────────────────────────
LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$LIB_DIR")"
SRC_DIR="$ROOT_DIR/Src"

# ── Colours ─────────────────────────────────────────────────────────────────
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
NC='\033[0m'

# ── Connection configuration ────────────────────────────────────────────────
# The dev container serves HTTPS; default to the hermetic harness port (16060).
TEST_APP_URL="${TEST_APP_URL:-https://127.0.0.1:16060}"
TEST_USERNAME="${TEST_USERNAME:-admin}"
TEST_PASSWORD="${TEST_PASSWORD:-admin}"

COOKIE_FILE="${COOKIE_FILE:-/tmp/wiregate_test_cookies.txt}"
CSRF_TOKEN_FILE="${CSRF_TOKEN_FILE:-/tmp/wiregate_test_csrf_token.txt}"

# curl options.  -sS = silent but show errors; -k accepts the self-signed cert.
CURL_INSECURE="${CURL_INSECURE:-1}"
CURL_BASE_OPTS=(-sS --connect-timeout 10 --max-time 60)
if [ "$CURL_INSECURE" = "1" ]; then
    CURL_BASE_OPTS+=(-k)
fi

# ── Per-suite request/response log ──────────────────────────────────────────
# init_suite() points this at test-results/logs/<suite>.log.  Until then, fall
# back to a temp file so early calls (e.g. health probes) still get recorded.
API_LOG="${API_LOG:-/tmp/wiregate_api_exchange.log}"

# Globals populated by api()
HTTP_STATUS=""
HTTP_BODY=""
HTTP_HEADERS=""
LAST_METHOD=""
LAST_URL=""

# ── Container lifecycle configuration ───────────────────────────────────────
WG_TEST_NETWORK="${WG_TEST_NETWORK:-wiregate-test}"
WG_TEST_REDIS="${WG_TEST_REDIS:-wiregate-test-redis}"
WG_TEST_IMAGE="${WG_TEST_IMAGE:-wiregate-test-deps:latest}"
WG_TEST_CONTAINER="${WG_TEST_CONTAINER:-wiregate-apitest}"
WG_TEST_PORT="${WG_TEST_PORT:-16060}"
WG_TEST_DATA_DIR="${WG_TEST_DATA_DIR:-$ROOT_DIR/.test-data/apitest}"

# traffic-weir binary: built once from Src/rust (musl, matching production) and
# bind-mounted into the container at /WireGate/traffic-weir so the rate-limit
# API works in the hermetic environment.  Cached across runs.
WG_TEST_WEIR_BIN="${WG_TEST_WEIR_BIN:-$ROOT_DIR/.test-data/bin/traffic-weir}"
WG_RUST_BUILDER_IMAGE="${WG_RUST_BUILDER_IMAGE:-rust:1.90-alpine}"

# ── Test infrastructure sidecars (Mailpit + OpenLDAP) ───────────────────────
# Real backing services on the test network so the Tier-3 infra suite exercises
# email delivery and LDAP bind/search/login for real instead of mocking them.
WG_TEST_MAILPIT="${WG_TEST_MAILPIT:-wiregate-test-mailpit}"
WG_MAILPIT_IMAGE="${WG_MAILPIT_IMAGE:-axllent/mailpit:latest}"
WG_TEST_SMTP_PORT="${WG_TEST_SMTP_PORT:-1025}"
WG_MAILPIT_HTTP_PORT="${WG_MAILPIT_HTTP_PORT:-8025}"

WG_TEST_LDAP="${WG_TEST_LDAP:-wiregate-test-ldap}"
WG_LDAP_IMAGE="${WG_LDAP_IMAGE:-osixia/openldap:1.5.0}"
WG_LDAP_PORT="${WG_LDAP_PORT:-389}"
WG_LDAP_ORG="${WG_LDAP_ORG:-WireGate}"
WG_LDAP_DOMAIN="${WG_LDAP_DOMAIN:-wiregate.local}"
WG_LDAP_BASE_DN="${WG_LDAP_BASE_DN:-dc=wiregate,dc=local}"
WG_LDAP_ADMIN_DN="${WG_LDAP_ADMIN_DN:-cn=admin,dc=wiregate,dc=local}"
WG_LDAP_ADMIN_PW="${WG_LDAP_ADMIN_PW:-adminpass}"
WG_LDAP_USERS_OU="${WG_LDAP_USERS_OU:-ou=users,dc=wiregate,dc=local}"
WG_LDAP_TEST_USER="${WG_LDAP_TEST_USER:-wiregateuser}"
WG_LDAP_TEST_PW="${WG_LDAP_TEST_PW:-testpass}"

# WIREGATE_CONTAINER is the container used for `docker exec` filesystem checks.
# When the harness owns the lifecycle it is set to WG_TEST_CONTAINER.  For
# standalone suite runs against an already-running instance, auto-detect a
# container whose name contains "wiregate".
if [ -z "${WIREGATE_CONTAINER:-}" ]; then
    detected=$(docker ps --format '{{.Names}}' 2>/dev/null | { grep -i 'wiregate' || true; } | head -1)
    WIREGATE_CONTAINER="${detected:-wiregate}"
fi
export WIREGATE_CONTAINER

# ── Test result tracking ────────────────────────────────────────────────────
declare -a TEST_RESULTS
TEST_RESULTS=()
SUITE_NAME="${SUITE_NAME:-suite}"
suite_start_time=0

init_test_results() {
    TEST_RESULTS=()
}

# init_suite NAME — set up logging + result tracking for a suite.
init_suite() {
    SUITE_NAME="$1"
    init_test_results
    suite_start_time=$(date +%s)
    mkdir -p "$ROOT_DIR/test-results/logs"
    API_LOG="$ROOT_DIR/test-results/logs/${SUITE_NAME}.log"
    : > "$API_LOG"
    {
        echo "=============================================================="
        echo "WireGate API test log — suite: ${SUITE_NAME}"
        echo "Started: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
        echo "Target:  ${TEST_APP_URL}"
        echo "=============================================================="
    } >> "$API_LOG"
}

# ── Low-level logging ───────────────────────────────────────────────────────
_log() { printf '%s\n' "$*" >> "$API_LOG"; }

# Record one full request/response exchange to the suite log.
_log_exchange() {
    local method="$1" url="$2" data="$3" csrf="$4"
    {
        echo ""
        echo "──── $(date -u +%H:%M:%SZ)  ${method} ${url}"
        echo "REQUEST:"
        echo "  > Content-Type: application/json"
        [ -n "$csrf" ] && echo "  > X-CSRF-Token: ${csrf:0:12}…(${#csrf} chars)"
        if [ -n "$data" ]; then
            echo "  > body: $data"
        else
            echo "  > body: (none)"
        fi
        echo "RESPONSE:"
        echo "  < HTTP ${HTTP_STATUS}"
        if [ -n "$HTTP_HEADERS" ]; then
            printf '%s\n' "$HTTP_HEADERS" | while IFS= read -r line; do
                [ -n "$line" ] && echo "  < $line"
            done
        fi
        echo "  < body: ${HTTP_BODY}"
    } >> "$API_LOG"
}

# ── Core request primitive ──────────────────────────────────────────────────
# api METHOD ENDPOINT [DATA]
#   Issues the request through curl, attaches session cookie + (for mutating
#   methods) the CSRF token, logs the full exchange, and populates:
#     HTTP_STATUS  — numeric HTTP status (000 on connection failure)
#     HTTP_HEADERS — raw response headers
#     HTTP_BODY    — raw response body
#   Always returns 0; callers assert on the globals.
api() {
    local method="$1" endpoint="$2" data="${3:-}"
    local url="${TEST_APP_URL}${endpoint}"
    LAST_METHOD="$method"
    LAST_URL="$url"

    local hdr_file body_file
    hdr_file=$(mktemp /tmp/wiregate_hdr.XXXXXX)
    body_file=$(mktemp /tmp/wiregate_body.XXXXXX)

    local opts=("${CURL_BASE_OPTS[@]}" -X "$method"
        -c "$COOKIE_FILE" -b "$COOKIE_FILE"
        -H "Content-Type: application/json"
        -D "$hdr_file" -o "$body_file" -w '%{http_code}')

    local csrf=""
    case "$method" in
        POST|PUT|PATCH|DELETE)
            csrf=$(get_csrf_token)
            [ -n "$csrf" ] && opts+=(-H "X-CSRF-Token: $csrf")
            ;;
    esac

    [ -n "$data" ] && opts+=(--data "$data")

    HTTP_STATUS=$(curl "${opts[@]}" "$url" 2>>"$API_LOG" || echo "000")
    HTTP_HEADERS=$(cat "$hdr_file" 2>/dev/null || echo "")
    HTTP_BODY=$(cat "$body_file" 2>/dev/null || echo "")
    rm -f "$hdr_file" "$body_file"

    _log_exchange "$method" "$url" "$data" "$csrf"
    return 0
}

# ── jq-free JSON inspection (grep/sed based) ────────────────────────────────
# Returns true value of the top-level "status" boolean: true | false | none.
json_status() {
    local body="${1:-$HTTP_BODY}"
    if printf '%s' "$body" | grep -Eq '"status"[[:space:]]*:[[:space:]]*true'; then
        echo "true"
    elif printf '%s' "$body" | grep -Eq '"status"[[:space:]]*:[[:space:]]*false'; then
        echo "false"
    else
        echo "none"
    fi
}

# json_field KEY [BODY] — extract first scalar value for "KEY".
# Handles string ("KEY":"val"), and number/bool ("KEY":val).
json_field() {
    local key="$1" body="${2:-$HTTP_BODY}" val
    val=$(printf '%s' "$body" \
        | grep -Eo "\"${key}\"[[:space:]]*:[[:space:]]*\"[^\"]*\"" \
        | head -1 | sed -E "s/.*:[[:space:]]*\"//; s/\"$//")
    if [ -z "$val" ]; then
        val=$(printf '%s' "$body" \
            | grep -Eo "\"${key}\"[[:space:]]*:[[:space:]]*(true|false|null|-?[0-9.]+)" \
            | head -1 | sed -E "s/.*:[[:space:]]*//")
    fi
    printf '%s' "$val"
}

# json_field_last KEY [BODY] — like json_field but returns the LAST match.
# Useful for "the most recently added element" in an array of objects (e.g. the
# last peer's id), without a JSON parser.
json_field_last() {
    local key="$1" body="${2:-$HTTP_BODY}" val
    val=$(printf '%s' "$body" \
        | grep -Eo "\"${key}\"[[:space:]]*:[[:space:]]*\"[^\"]*\"" \
        | sed -E "s/.*:[[:space:]]*\"//; s/\"$//" | awk 'END{print}')
    if [ -z "$val" ]; then
        val=$(printf '%s' "$body" \
            | grep -Eo "\"${key}\"[[:space:]]*:[[:space:]]*(true|false|null|-?[0-9.]+)" \
            | sed -E "s/.*:[[:space:]]*//" | awk 'END{print}')
    fi
    printf '%s' "$val"
}

# json_has_key KEY [BODY] — true if the key appears in the body at all.
json_has_key() {
    local key="$1" body="${2:-$HTTP_BODY}"
    printf '%s' "$body" | grep -Eq "\"${key}\"[[:space:]]*:"
}

# first_config_name [BODY] — first configuration "Name"/"name" in a config list.
first_config_name() {
    local body="${1:-$HTTP_BODY}"
    printf '%s' "$body" \
        | grep -Eo '"[Nn]ame"[[:space:]]*:[[:space:]]*"[^"]+"' \
        | head -1 | sed -E 's/.*:[[:space:]]*"//; s/"$//'
}

# body_contains SUBSTR [BODY] — literal substring match on the body.
body_contains() {
    local needle="$1" body="${2:-$HTTP_BODY}"
    printf '%s' "$body" | grep -qF -- "$needle"
}

# ── Assertion helpers ────────────────────────────────────────────────────────
# Each records a pass/fail directly and embeds response context (status + body
# snippet) in the failure message; full detail lives in the suite log.

# _ctx — short context string for failure messages.
_ctx() {
    local snip="${HTTP_BODY:0:200}"
    echo "HTTP ${HTTP_STATUS}; body: ${snip}; see ${API_LOG}"
}

# assert_http NAME EXPECTED_CODE — assert the last response had EXPECTED_CODE.
assert_http() {
    local name="$1" expected="$2"
    if [ "$HTTP_STATUS" = "$expected" ]; then
        test_pass "$name"
        return 0
    fi
    test_fail "$name" "expected HTTP $expected, got $(_ctx)"
    return 1
}

# assert_ok NAME — assert HTTP 200 AND JSON status=true.  The common success case.
assert_ok() {
    local name="$1"
    if [ "$HTTP_STATUS" != "200" ]; then
        test_fail "$name" "expected HTTP 200, got $(_ctx)"
        return 1
    fi
    if [ "$(json_status)" != "true" ]; then
        test_fail "$name" "expected status=true, got $(_ctx)"
        return 1
    fi
    test_pass "$name"
    return 0
}

# assert_well_formed NAME — assert HTTP 200 and a well-formed JSON status field
# (true OR false), WITHOUT asserting the verdict.  Use this only for endpoints
# whose status legitimately depends on the environment (e.g. an optional binary
# is absent, or a feature is disabled): we verify the endpoint handled the
# request and returned valid JSON rather than erroring (500 / malformed body).
# This is deliberately distinct from the old "true or false both pass" habit —
# the name documents that the verdict is intentionally not asserted here.
assert_well_formed() {
    local name="$1"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" != "none" ]; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "expected HTTP 200 with a status field, got $(_ctx)"
    return 1
}

# assert_status_true NAME — JSON status=true (any 2xx assumed by caller).
assert_status_true() {
    local name="$1"
    if [ "$(json_status)" = "true" ]; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "expected status=true, got $(_ctx)"
    return 1
}

# assert_status_false NAME — JSON status=false (expected-failure responses).
assert_status_false() {
    local name="$1"
    if [ "$(json_status)" = "false" ]; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "expected status=false, got $(_ctx)"
    return 1
}

# assert_field_present NAME KEY — key exists in the response body.
assert_field_present() {
    local name="$1" key="$2"
    if json_has_key "$key"; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "field \"$key\" not present; $(_ctx)"
    return 1
}

# assert_field_eq NAME KEY EXPECTED — scalar field equals EXPECTED.
assert_field_eq() {
    local name="$1" key="$2" expected="$3" actual
    actual=$(json_field "$key")
    if [ "$actual" = "$expected" ]; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "expected ${key}=${expected}, got ${key}=${actual}; $(_ctx)"
    return 1
}

# assert_body_contains NAME SUBSTR — literal substring present in the body.
assert_body_contains() {
    local name="$1" needle="$2"
    if body_contains "$needle"; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "body does not contain \"$needle\"; $(_ctx)"
    return 1
}

# refute_body_contains NAME SUBSTR — literal substring absent from the body.
refute_body_contains() {
    local name="$1" needle="$2"
    if ! body_contains "$needle"; then
        test_pass "$name"; return 0
    fi
    test_fail "$name" "body unexpectedly contains \"$needle\"; $(_ctx)"
    return 1
}

# ── Backward-compatible helpers (used by the mesh/integration rigs) ──────────
# The multi-server rigs (mesh_test_rig.sh, multi_client_test.sh, etc.) were
# written against the original request/assert API.  These thin, jq-free wrappers
# preserve that contract while routing through the logged api() primitive.

# test_request METHOD ENDPOINT DATA EXPECTED_STATUS [NAME]
#   Echoes the response body on stdout (so callers can capture it) and returns 0
#   when the HTTP status equals EXPECTED_STATUS, 1 otherwise.
test_request() {
    local method="$1" endpoint="$2" data="${3:-}" expected="${4:-}" name="${5:-}"
    api "$method" "$endpoint" "$data"
    printf '%s' "$HTTP_BODY"
    if [ -n "$expected" ] && [ "$HTTP_STATUS" != "$expected" ]; then
        echo "Expected HTTP $expected, got $HTTP_STATUS for $method $endpoint" >&2
        return 1
    fi
    return 0
}

# assert_json_status RESPONSE [NAME] — true if the body has status=true.
assert_json_status() {
    [ "$(json_status "${1:-$HTTP_BODY}")" = "true" ]
}

# assert_json_field_exists RESPONSE FIELD [NAME] — true if FIELD's last key
# (".data.csrf_token" -> "csrf_token") is present in the body.
assert_json_field_exists() {
    local resp="$1" field="$2" key
    key="${field##*.}"
    json_has_key "$key" "$resp"
}

# assert_json_field_equals RESPONSE FIELD EXPECTED [NAME]
assert_json_field_equals() {
    local resp="$1" field="$2" expected="$3" key
    key="${field##*.}"
    [ "$(json_field "$key" "$resp")" = "$expected" ]
}

# assert_json_status_and_data RESPONSE [NAME] — status=true AND a non-empty data key.
assert_json_status_and_data() {
    local resp="${1:-$HTTP_BODY}"
    [ "$(json_status "$resp")" = "true" ] && json_has_key "data" "$resp"
}

# ── Result recording ─────────────────────────────────────────────────────────
test_pass() {
    local name="$1"
    TEST_RESULTS+=("PASS:$name")
    echo -e "${GREEN}✓${NC} $name"
}

test_fail() {
    local name="$1" message="${2:-}"
    TEST_RESULTS+=("FAIL:$name:$message")
    echo -e "${RED}✗${NC} $name"
    [ -n "$message" ] && echo -e "  ${RED}Error:${NC} $message" >&2
    _log "ASSERTION FAILED: $name — $message"
}

test_skip() {
    local name="$1" reason="${2:-}"
    TEST_RESULTS+=("SKIP:$name:$reason")
    echo -e "${YELLOW}⊘${NC} $name${reason:+ ($reason)}"
}

# ── Session / CSRF ───────────────────────────────────────────────────────────
get_csrf_token() {
    if [ -s "$CSRF_TOKEN_FILE" ]; then
        cat "$CSRF_TOKEN_FILE"
        return 0
    fi
    local resp token
    resp=$(curl "${CURL_BASE_OPTS[@]}" -c "$COOKIE_FILE" -b "$COOKIE_FILE" \
        -H "Content-Type: application/json" \
        "${TEST_APP_URL}/api/csrf-token" 2>>"$API_LOG" || echo "")
    token=$(printf '%s' "$resp" \
        | grep -Eo '"(csrf_token|token)"[[:space:]]*:[[:space:]]*"[^"]+"' \
        | head -1 | sed -E 's/.*:[[:space:]]*"//; s/"$//')
    if [ -n "$token" ]; then
        echo "$token" > "$CSRF_TOKEN_FILE"
        printf '%s' "$token"
    fi
}

# check_session — true if the stored cookie still maps to an authenticated
# session.  Refreshes the CSRF token when valid.
check_session() {
    [ -s "$COOKIE_FILE" ] || return 1
    local resp
    resp=$(curl "${CURL_BASE_OPTS[@]}" -b "$COOKIE_FILE" \
        -H "Content-Type: application/json" \
        "${TEST_APP_URL}/api/validateAuthentication" 2>>"$API_LOG" || echo "")
    if printf '%s' "$resp" | grep -Eq '"data"[[:space:]]*:[[:space:]]*true'; then
        [ -s "$CSRF_TOKEN_FILE" ] || get_csrf_token > /dev/null
        return 0
    fi
    return 1
}

# authenticate — log in and cache the CSRF token.  Retries on rate limiting.
authenticate() {
    if check_session; then
        return 0
    fi
    rm -f "$CSRF_TOKEN_FILE"

    local max_retries=3 retry_delay=2 attempt=0 resp status message
    while [ $attempt -lt $max_retries ]; do
        resp=$(curl "${CURL_BASE_OPTS[@]}" -c "$COOKIE_FILE" -b "$COOKIE_FILE" \
            -X POST -H "Content-Type: application/json" \
            -d "{\"username\":\"$TEST_USERNAME\",\"password\":\"$TEST_PASSWORD\"}" \
            "${TEST_APP_URL}/api/authenticate" 2>>"$API_LOG" || echo "")
        status=$(json_status "$resp")
        if [ "$status" = "true" ]; then
            break
        fi
        message=$(json_field "message" "$resp")
        if printf '%s' "$message" | grep -qi "rate limit"; then
            attempt=$((attempt + 1))
            if [ $attempt -lt $max_retries ]; then
                echo "Rate limited, waiting ${retry_delay}s before retry ($attempt/$max_retries)..." >&2
                sleep "$retry_delay"
                retry_delay=$((retry_delay * 2))
            else
                echo "Authentication failed (rate limited): $message" >&2
                return 1
            fi
        else
            echo "Authentication failed: ${message:-unknown error}" >&2
            return 1
        fi
    done

    if [ "$status" != "true" ]; then
        echo "Authentication failed after $max_retries attempts" >&2
        return 1
    fi

    if [ -z "$(get_csrf_token)" ]; then
        echo "Failed to obtain CSRF token after authentication" >&2
        return 1
    fi
    return 0
}

# ensure_session — authenticate once for a suite, printing status.
ensure_session() {
    if check_session 2>/dev/null; then
        echo "Using existing session"
    else
        echo "Authenticating..."
        rm -f "$COOKIE_FILE"
        if ! authenticate; then
            echo "Failed to authenticate against ${TEST_APP_URL}" >&2
            return 1
        fi
        echo "Authentication successful"
    fi
}

# ── Container helpers (docker exec into the WireGate container) ──────────────
check_container() {
    docker ps --format '{{.Names}}' 2>/dev/null | grep -q "^${WIREGATE_CONTAINER}$"
}

# container_exec CMD — run CMD inside the WireGate container.
#   0 = success, 1 = command failed (stderr in CONTAINER_EXEC_STDERR),
#   2 = container not running.
CONTAINER_EXEC_STDERR=""
container_exec() {
    local cmd="$1"
    CONTAINER_EXEC_STDERR=""
    check_container || return 2
    local stderr_file
    stderr_file=$(mktemp /tmp/wiregate_cexec.XXXXXX)
    docker exec "${WIREGATE_CONTAINER}" sh -c "$cmd" 2>"$stderr_file"
    local rc=$?
    if [ $rc -ne 0 ]; then
        CONTAINER_EXEC_STDERR=$(cat "$stderr_file" 2>/dev/null || echo "")
    fi
    rm -f "$stderr_file"
    [ $rc -eq 0 ] && return 0 || return 1
}

# ── Hermetic container lifecycle ─────────────────────────────────────────────
_ensure_network() {
    docker network inspect "$WG_TEST_NETWORK" >/dev/null 2>&1 && return 0
    echo "Creating docker network ${WG_TEST_NETWORK}..."
    docker network create "$WG_TEST_NETWORK" >/dev/null
}

_ensure_redis() {
    if docker ps --format '{{.Names}}' | grep -q "^${WG_TEST_REDIS}$"; then
        return 0
    fi
    docker rm -f "$WG_TEST_REDIS" >/dev/null 2>&1 || true
    echo "Starting Redis (${WG_TEST_REDIS})..."
    docker run -d --name "$WG_TEST_REDIS" --network "$WG_TEST_NETWORK" \
        redis:7-alpine redis-server --save "" --appendonly no >/dev/null
}

# ensure_traffic_weir — build the traffic-weir musl binary if not already cached.
# Uses a throwaway rust:alpine builder against Src/rust so the result matches the
# production binary and needs no host Rust toolchain.  Returns 0 if the binary is
# available afterwards, 1 otherwise (callers then skip rate-limit tests).
ensure_traffic_weir() {
    if [ -x "$WG_TEST_WEIR_BIN" ]; then
        return 0
    fi
    if [ ! -d "$ROOT_DIR/Src/rust" ]; then
        echo "traffic-weir: Src/rust not found; rate-limit tests will skip" >&2
        return 1
    fi
    echo "Building traffic-weir (musl) via ${WG_RUST_BUILDER_IMAGE}..."
    mkdir -p "$(dirname "$WG_TEST_WEIR_BIN")"
    if docker run --rm -v "$ROOT_DIR/Src/rust:/src" -w /src "$WG_RUST_BUILDER_IMAGE" \
        sh -c "apk add --no-cache musl-dev build-base pkgconfig >/dev/null 2>&1; \
               cargo build --release --bin traffic-weir && \
               cp target/release/traffic-weir /src/.weir-out" >>"$API_LOG" 2>&1; then
        cp "$ROOT_DIR/Src/rust/.weir-out" "$WG_TEST_WEIR_BIN"
        rm -f "$ROOT_DIR/Src/rust/.weir-out"
        chmod +x "$WG_TEST_WEIR_BIN"
        echo "traffic-weir built: $WG_TEST_WEIR_BIN"
        return 0
    fi
    echo "traffic-weir build failed; rate-limit tests will skip (see ${API_LOG})" >&2
    return 1
}

# wiregate_up — start a fresh ephemeral WireGate container (+ deps).
wiregate_up() {
    echo "=== Bringing up hermetic WireGate (${WG_TEST_CONTAINER}) ==="
    _ensure_network
    _ensure_redis

    docker rm -f "$WG_TEST_CONTAINER" >/dev/null 2>&1 || true
    rm -rf "$WG_TEST_DATA_DIR"
    mkdir -p "$WG_TEST_DATA_DIR/db" "$WG_TEST_DATA_DIR/wg"

    # Make traffic-weir available inside the container when possible.
    local weir_mount=()
    if ensure_traffic_weir; then
        weir_mount=(-v "$WG_TEST_WEIR_BIN:/WireGate/traffic-weir:ro")
    fi

    docker run -d --name "$WG_TEST_CONTAINER" \
        --network "$WG_TEST_NETWORK" \
        --cap-add NET_ADMIN \
        -v "$SRC_DIR:/app" \
        -v "$ROOT_DIR/Src/sbin:/WireGate/sbin" \
        -v "$ROOT_DIR/configs/cps_patterns:/WireGate/configs/cps_patterns" \
        -v "$WG_TEST_DATA_DIR/db:/data" \
        -v "$WG_TEST_DATA_DIR/wg:/etc/wireguard" \
        "${weir_mount[@]}" \
        -p "${WG_TEST_PORT}:${WG_TEST_PORT}" \
        -w /app \
        -e PYTHONPATH=/app \
        -e CONFIGURATION_PATH=/data \
        -e WGD_CONF_PATH=/etc/wireguard \
        -e REDIS_HOST="$WG_TEST_REDIS" \
        -e REDIS_PASSWORD= \
        -e DASHBOARD_TYPE=simple \
        -e DASHBOARD_MODE=development \
        -e WGD_REMOTE_ENDPOINT_PORT="$WG_TEST_PORT" \
        -e WGD_USER="$TEST_USERNAME" \
        -e WGD_PASS="$TEST_PASSWORD" \
        "$WG_TEST_IMAGE" /build/venv/bin/python wiregate.py --loglevel INFO >/dev/null

    export WIREGATE_CONTAINER="$WG_TEST_CONTAINER"
    export TEST_APP_URL="https://127.0.0.1:${WG_TEST_PORT}"
}

# wiregate_wait_healthy [timeout_seconds] — block until /api/health is 200.
wiregate_wait_healthy() {
    local timeout="${1:-90}" waited=0 code
    echo "Waiting for WireGate to become healthy (timeout ${timeout}s)..."
    while [ $waited -lt $timeout ]; do
        code=$(curl "${CURL_BASE_OPTS[@]}" -o /dev/null -w '%{http_code}' \
            "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")
        if [ "$code" = "200" ]; then
            echo -e "${GREEN}WireGate is healthy${NC} (after ${waited}s)"
            return 0
        fi
        sleep 2
        waited=$((waited + 2))
    done
    echo -e "${RED}WireGate did not become healthy within ${timeout}s${NC}" >&2
    echo "--- Last 40 lines of container log ---" >&2
    docker logs "$WG_TEST_CONTAINER" 2>&1 | sed -n "$(( $(docker logs "$WG_TEST_CONTAINER" 2>&1 | wc -l) - 40 + 1 )),\$p" >&2 || true
    return 1
}

# ── Test infrastructure sidecar: Mailpit (real SMTP) ────────────────────────
# Mailpit is a real SMTP server with an HTTP API.  WireGate points its Email/*
# settings at it and completes a real SMTP transaction; the HTTP API then lets
# the suite verify the message actually arrived (subject/body match).
#
# MP_SMTP_AUTH_ACCEPT_ANY accepts any credentials (WireGate's smtplib.login() is
# mandatory) and MP_SMTP_AUTH_ALLOW_INSECURE permits AUTH without TLS, matching
# the encryption:NONE settings the suite configures.
mailpit_up() {
    _ensure_network
    docker rm -f "$WG_TEST_MAILPIT" >/dev/null 2>&1 || true
    echo "Starting Mailpit (${WG_TEST_MAILPIT}:${WG_TEST_SMTP_PORT})..."
    docker run -d --name "$WG_TEST_MAILPIT" --network "$WG_TEST_NETWORK" \
        -e MP_SMTP_AUTH_ACCEPT_ANY=1 \
        -e MP_SMTP_AUTH_ALLOW_INSECURE=1 \
        "$WG_MAILPIT_IMAGE" >/dev/null || return 1
    # Wait for the HTTP API to answer.
    local i
    for i in $(seq 1 30); do
        if docker exec "$WG_TEST_MAILPIT" \
            wget -qO- "http://127.0.0.1:${WG_MAILPIT_HTTP_PORT}/api/v1/info" >/dev/null 2>&1; then
            return 0
        fi
        sleep 1
    done
    echo "Mailpit did not become ready" >&2
    docker logs "$WG_TEST_MAILPIT" 2>&1 | sed -n '1,20p' >&2 || true
    return 1
}

mailpit_down() {
    docker rm -f "$WG_TEST_MAILPIT" >/dev/null 2>&1 || true
}

# mailpit_messages_contain SUBSTR — true if any message in the Mailpit inbox
# contains SUBSTR (matched literally against the raw /api/v1/messages JSON).
# jq-free: queries the HTTP API from inside the container and greps the body.
mailpit_messages_contain() {
    local needle="$1"
    docker exec "$WG_TEST_MAILPIT" \
        wget -qO- "http://127.0.0.1:${WG_MAILPIT_HTTP_PORT}/api/v1/messages" 2>/dev/null \
        | grep -qF -- "$needle"
}

# ── Test infrastructure sidecar: OpenLDAP ───────────────────────────────────
# A real OpenLDAP server seeded with an admin, a users OU and one test account,
# so /api/testLDAPConnection, settings round-trips and LDAP login through
# /api/authenticate exercise the real ldap3 bind/search/login path.
ldap_up() {
    local ldif="$LIB_DIR/tests/fixtures/ldap/bootstrap.ldif"
    if [ ! -f "$ldif" ]; then
        echo "LDAP bootstrap LDIF not found at $ldif" >&2
        return 1
    fi
    _ensure_network
    docker rm -f "$WG_TEST_LDAP" >/dev/null 2>&1 || true
    echo "Starting OpenLDAP (${WG_TEST_LDAP}:${WG_LDAP_PORT})..."
    # osixia/openldap auto-imports *.ldif from /container/service/slapd/assets/config/bootstrap/ldif/custom
    docker run -d --name "$WG_TEST_LDAP" --network "$WG_TEST_NETWORK" \
        -e LDAP_ORGANISATION="$WG_LDAP_ORG" \
        -e LDAP_DOMAIN="$WG_LDAP_DOMAIN" \
        -e LDAP_ADMIN_PASSWORD="$WG_LDAP_ADMIN_PW" \
        -v "$ldif:/container/service/slapd/assets/config/bootstrap/ldif/custom/bootstrap.ldif:ro" \
        "$WG_LDAP_IMAGE" --copy-service >/dev/null || return 1
    # Wait until an authenticated search on the seeded base DN succeeds.
    local i
    for i in $(seq 1 30); do
        if docker exec "$WG_TEST_LDAP" \
            ldapsearch -x -H "ldap://localhost:${WG_LDAP_PORT}" \
                -D "$WG_LDAP_ADMIN_DN" -w "$WG_LDAP_ADMIN_PW" \
                -b "$WG_LDAP_USERS_OU" "(uid=${WG_LDAP_TEST_USER})" >/dev/null 2>&1; then
            return 0
        fi
        sleep 1
    done
    echo "OpenLDAP did not become ready (seeded user not searchable)" >&2
    docker logs "$WG_TEST_LDAP" 2>&1 | sed -n '1,30p' >&2 || true
    return 1
}

ldap_down() {
    docker rm -f "$WG_TEST_LDAP" >/dev/null 2>&1 || true
}

# ── Sidecar orchestration ────────────────────────────────────────────────────
# test_sidecars_up — start Mailpit + OpenLDAP.  Returns 0 only if BOTH are
# ready, so the runner can fail fast rather than silently skipping infra groups.
test_sidecars_up() {
    local ok=0
    mailpit_up || ok=1
    ldap_up || ok=1
    return $ok
}

test_sidecars_down() {
    mailpit_down
    ldap_down
}

# wiregate_down — tear down the ephemeral container + sidecars (honours
# KEEP_CONTAINERS).
wiregate_down() {
    if [ "${KEEP_CONTAINERS:-0}" = "1" ]; then
        echo "KEEP_CONTAINERS=1 — leaving ${WG_TEST_CONTAINER} running"
        return 0
    fi
    echo "Tearing down ${WG_TEST_CONTAINER}..."
    docker rm -f "$WG_TEST_CONTAINER" >/dev/null 2>&1 || true
    test_sidecars_down
}

# ── Reporting ────────────────────────────────────────────────────────────────
_json_escape() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

generate_json_report() {
    local suite="$1" start_time="$2" end_time="$3" output_file="$4"
    local duration=$((end_time - start_time))
    local passed=0 failed=0 skipped=0
    local -a tests_json=()

    for result in "${TEST_RESULTS[@]}"; do
        IFS=':' read -r status name message <<< "$result"
        case "$status" in
            PASS)
                passed=$((passed + 1))
                tests_json+=("{\"name\":\"$(_json_escape "$name")\",\"status\":\"pass\",\"message\":\"\"}")
                ;;
            FAIL)
                failed=$((failed + 1))
                tests_json+=("{\"name\":\"$(_json_escape "$name")\",\"status\":\"fail\",\"message\":\"$(_json_escape "$message")\"}")
                ;;
            SKIP)
                skipped=$((skipped + 1))
                tests_json+=("{\"name\":\"$(_json_escape "$name")\",\"status\":\"skip\",\"message\":\"$(_json_escape "$message")\"}")
                ;;
        esac
    done

    local tests_array
    tests_array=$(IFS=','; echo "${tests_json[*]}")

    mkdir -p "$(dirname "$output_file")"
    cat > "$output_file" <<EOF
{
  "timestamp": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "suite": "$suite",
  "total_tests": ${#TEST_RESULTS[@]},
  "passed": $passed,
  "failed": $failed,
  "skipped": $skipped,
  "duration_seconds": $duration,
  "tests": [$tests_array]
}
EOF
}

print_summary() {
    local suite_name="$1"
    local passed=0 failed=0 skipped=0

    for result in "${TEST_RESULTS[@]}"; do
        IFS=':' read -r status name message <<< "$result"
        case "$status" in
            PASS) passed=$((passed + 1)) ;;
            FAIL) failed=$((failed + 1)) ;;
            SKIP) skipped=$((skipped + 1)) ;;
        esac
    done

    echo ""
    echo "=========================================="
    echo "Test Summary: $suite_name"
    echo "=========================================="
    echo "Total:  ${#TEST_RESULTS[@]}"
    echo -e "${GREEN}Passed: $passed${NC}"
    echo -e "${RED}Failed: $failed${NC}"
    [ $skipped -gt 0 ] && echo -e "${YELLOW}Skipped: $skipped${NC}"
    echo "Log:    ${API_LOG}"
    echo "=========================================="
    echo ""

    [ $failed -eq 0 ]
}

# finish_suite — write the JSON report, print the summary, set exit status.
finish_suite() {
    local label="${1:-$SUITE_NAME}"
    local end_time
    end_time=$(date +%s)
    generate_json_report "$SUITE_NAME" "$suite_start_time" "$end_time" \
        "$ROOT_DIR/test-results/api-tests-${SUITE_NAME}.json" || true
    print_summary "$label"
}
