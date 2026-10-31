#!/bin/bash
# =============================================================================
# WireGate API test library  (jq-free)
# =============================================================================
#
# Design goals:
#
#   1. Live container — the suites run against the real docker-compose stack
#      (docker-compose.yml + docker-compose.test.yml) brought up by compose_up,
#      reachable on the dashboard port (default 6060).  No ephemeral image
#      builds, no bespoke container fleets: tests exercise the production image
#      exactly as it ships.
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

# ── Load .env ────────────────────────────────────────────────────────────────
# Load the live stack's .env so credentials and ports come from the same
# configuration the running container uses, rather than hard-coded guesses.
#
# We deliberately do NOT `source` the file: docker-compose treats env_file
# values as literal strings, whereas `.` would run shell word-splitting and
# command substitution over them.  A value like
#   WGD_PEER_ENDPOINT_ALLOWED_IP=0.0.0.0/0, ::/0
# would make bash try to execute "::/0".  Parse KEY=VALUE lines ourselves and
# export each value verbatim instead.
load_env() {
    local env_file="${WG_ENV_FILE:-$ROOT_DIR/.env}"
    [ -f "$env_file" ] || return 0
    local line key val
    while IFS= read -r line || [ -n "$line" ]; do
        # Skip blank lines and comments.
        case "$line" in
            ''|[[:space:]]*\#*|\#*) continue ;;
        esac
        # Drop an optional "export " prefix.
        line="${line#export }"
        # Must be a KEY=VALUE assignment.
        [ "${line%%=*}" = "$line" ] && continue
        key="${line%%=*}"
        val="${line#*=}"
        # Trim surrounding whitespace from the key.
        key="${key#"${key%%[![:space:]]*}"}"
        key="${key%"${key##*[![:space:]]}"}"
        # Only accept valid shell identifiers as keys.
        case "$key" in
            ''|[!a-zA-Z_]*|*[!a-zA-Z0-9_]*) continue ;;
        esac
        # Strip trailing inline comments from unquoted values (e.g.
        # DASHBOARD_TYPE=simple # comment) the same way docker-compose env_file
        # treats them, so mode switches do not see "simple # comment".
        case "$val" in
            \"*|\'*) ;;
            *)
                val="${val%%[[:space:]]#*}"
                val="${val%"${val##*[![:space:]]}"}"
                val="${val#"${val%%[![:space:]]*}"}"
                ;;
        esac
        # Strip one layer of matching surrounding quotes from the value.
        if [ "${val#\"}" != "$val" ] && [ "${val%\"}" != "$val" ]; then
            val="${val#\"}"; val="${val%\"}"
        elif [ "${val#\'}" != "$val" ] && [ "${val%\'}" != "$val" ]; then
            val="${val#\'}"; val="${val%\'}"
        fi
        # Don't overwrite a variable already set in the environment
        # (e.g. DASHBOARD_TYPE exported by the CI runner for scale mode).
        [ -n "${!key+x}" ] || export "$key=$val"
    done < "$env_file"
}
load_env

# ── Dashboard mode + per-mode result paths ───────────────────────────────────
# DASHBOARD_TYPE: simple (SQLite) or scale (PostgreSQL + Redis).  When set,
# JSON reports and suite logs land under test-results/<mode>/.
WG_DASHBOARD_TYPE="${WG_DASHBOARD_TYPE:-${DASHBOARD_TYPE:-}}"
if [ -n "$WG_DASHBOARD_TYPE" ]; then
    export WG_DASHBOARD_TYPE
    export DASHBOARD_TYPE="$WG_DASHBOARD_TYPE"
    export WG_TEST_RESULTS_DIR="${WG_TEST_RESULTS_DIR:-$ROOT_DIR/test-results/$WG_DASHBOARD_TYPE}"
else
    export WG_TEST_RESULTS_DIR="${WG_TEST_RESULTS_DIR:-$ROOT_DIR/test-results}"
fi

# ── Connection configuration ────────────────────────────────────────────────
# The live container serves HTTPS on the dashboard port published by
# docker-compose.yml (6060).  With docker-compose.test.yml, default to the TCP
# proxy on 6080 — direct publish of wiregate:6060 can TLS-reset on some hosts.
# Credentials default to WGD_USER / WGD_PASS from .env (TEST_USERNAME / TEST_PASSWORD).
if [ -f "$ROOT_DIR/docker-compose.test.yml" ] && [ -z "${WG_TEST_PORT:-}" ]; then
    WG_TEST_PORT=6080
else
    WG_TEST_PORT="${WG_TEST_PORT:-6060}"
fi
TEST_APP_URL="${TEST_APP_URL:-https://127.0.0.1:${WG_TEST_PORT}}"
TEST_USERNAME="${TEST_USERNAME:-${WGD_USER:-admin}}"
TEST_PASSWORD="${TEST_PASSWORD:-${WGD_PASS:-admin}}"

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

# ── Live stack (docker compose) configuration ───────────────────────────────
# The suites run against the real compose stack: the production
# docker-compose.yml plus the docker-compose.test.yml overlay (sidecars).
WG_COMPOSE_FILE="${WG_COMPOSE_FILE:-docker-compose.yml}"
WG_COMPOSE_TEST_FILE="${WG_COMPOSE_TEST_FILE:-docker-compose.test.yml}"
WG_COMPOSE_FILES=(-f "$WG_COMPOSE_FILE" -f "$WG_COMPOSE_TEST_FILE")
if [ -n "${WG_COMPOSE_CI_FILE:-}" ] && [ -f "$ROOT_DIR/$WG_COMPOSE_CI_FILE" ]; then
    WG_COMPOSE_FILES+=(-f "$WG_COMPOSE_CI_FILE")
fi
# Optional extra overlay appended LAST so it wins on conflicting keys.  Used by
# the dedicated rate-limit job to flip TESTING_MODE off (docker-compose.ratelimit.yml)
# without disturbing the main stack that every other suite relies on.
if [ -n "${WG_COMPOSE_EXTRA_FILE:-}" ] && [ -f "$ROOT_DIR/$WG_COMPOSE_EXTRA_FILE" ]; then
    WG_COMPOSE_FILES+=(-f "$WG_COMPOSE_EXTRA_FILE")
fi

# WIREGATE_CONTAINER is the live dashboard container used for `docker exec`
# filesystem/state checks.  It is the compose service container_name.
WIREGATE_CONTAINER="${WIREGATE_CONTAINER:-wiregate}"
export WIREGATE_CONTAINER

# WG_TEST_CLIENT is the WireGuard-capable client sidecar (docker-compose.test.yml)
# used by the tunnel / rate-limit suites.
WG_TEST_CLIENT="${WG_TEST_CLIENT:-wiregate-test-client}"

# Optional second node (docker-compose.test.yml, profile: mesh).
WG_NODE_B_CONTAINER="${WG_NODE_B_CONTAINER:-wiregate-node-b}"
WG_NODE_B_PORT="${WG_NODE_B_PORT:-6061}"
WG_NODE_B_URL="${WG_NODE_B_URL:-https://127.0.0.1:${WG_NODE_B_PORT}}"

# ── Test infrastructure sidecars (Mailpit + OpenLDAP) ───────────────────────
# Real backing services on the compose network so the Tier-3 infra suite
# exercises email delivery and LDAP bind/search/login for real.  These names
# match the docker-compose.test.yml service/container names, which the live
# WireGate container resolves by hostname over the compose network.
WG_TEST_MAILPIT="${WG_TEST_MAILPIT:-wiregate-test-mailpit}"
WG_TEST_SMTP_PORT="${WG_TEST_SMTP_PORT:-1025}"
WG_MAILPIT_HTTP_PORT="${WG_MAILPIT_HTTP_PORT:-8025}"

WG_TEST_LDAP="${WG_TEST_LDAP:-wiregate-test-ldap}"
WG_LDAP_PORT="${WG_LDAP_PORT:-389}"
WG_LDAP_ORG="${WG_LDAP_ORG:-WireGate}"
WG_LDAP_DOMAIN="${WG_LDAP_DOMAIN:-wiregate.local}"
WG_LDAP_BASE_DN="${WG_LDAP_BASE_DN:-dc=wiregate,dc=local}"
WG_LDAP_ADMIN_DN="${WG_LDAP_ADMIN_DN:-cn=admin,dc=wiregate,dc=local}"
WG_LDAP_ADMIN_PW="${WG_LDAP_ADMIN_PW:-adminpass}"
WG_LDAP_USERS_OU="${WG_LDAP_USERS_OU:-ou=users,dc=wiregate,dc=local}"
WG_LDAP_TEST_USER="${WG_LDAP_TEST_USER:-wiregateuser}"
WG_LDAP_TEST_PW="${WG_LDAP_TEST_PW:-testpass}"

# ── Test result tracking ────────────────────────────────────────────────────
declare -a TEST_RESULTS
TEST_RESULTS=()
SUITE_NAME="${SUITE_NAME:-suite}"
suite_start_time=0

init_test_results() {
    TEST_RESULTS=()
}

# Print a visible phase header in suite logs.
section() {
    echo ""
    echo "========== $* =========="
    echo ""
}

# init_suite NAME — set up logging + result tracking for a suite.
init_suite() {
    SUITE_NAME="$1"
    init_test_results
    suite_start_time=$(date +%s)
    mkdir -p "$WG_TEST_RESULTS_DIR/logs"
    API_LOG="$WG_TEST_RESULTS_DIR/logs/${SUITE_NAME}.log"
    : > "$API_LOG"
    {
        echo "=============================================================="
        echo "WireGate API test log — suite: ${SUITE_NAME}"
        echo "Started: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
        echo "Target:  ${TEST_APP_URL}"
        [ -n "${WG_DASHBOARD_TYPE:-}" ] && echo "Mode:    DASHBOARD_TYPE=${WG_DASHBOARD_TYPE}"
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

    HTTP_STATUS=$(curl "${opts[@]}" "$url" 2>>"$API_LOG" || true)
    HTTP_STATUS="${HTTP_STATUS//$'
'/}"
    [ -n "$HTTP_STATUS" ] || HTTP_STATUS="000"

    HTTP_HEADERS=$(cat "$hdr_file" 2>/dev/null || echo "")
    HTTP_BODY=$(cat "$body_file" 2>/dev/null || echo "")

    # One retry after re-auth when the session cookie expired mid-suite.
    if [ "$HTTP_STATUS" = "401" ] && [ "$endpoint" != "/api/authenticate" ]; then
        if refresh_session 2>/dev/null; then
            opts=("${CURL_BASE_OPTS[@]}" -X "$method"
                -c "$COOKIE_FILE" -b "$COOKIE_FILE"
                -H "Content-Type: application/json"
                -D "$hdr_file" -o "$body_file" -w '%{http_code}')
            csrf=""
            case "$method" in
                POST|PUT|PATCH|DELETE)
                    csrf=$(get_csrf_token)
                    [ -n "$csrf" ] && opts+=(-H "X-CSRF-Token: $csrf")
                    ;;
            esac
            [ -n "$data" ] && opts+=(--data "$data")
            HTTP_STATUS=$(curl "${opts[@]}" "$url" 2>>"$API_LOG" || true)
            HTTP_STATUS="${HTTP_STATUS//$'
'/}"
            [ -n "$HTTP_STATUS" ] || HTTP_STATUS="000"
            HTTP_HEADERS=$(cat "$hdr_file" 2>/dev/null || echo "")
            HTTP_BODY=$(cat "$body_file" 2>/dev/null || echo "")
        fi
    fi

    rm -f "$hdr_file" "$body_file"

    _log_exchange "$method" "$url" "$data" "$csrf"
    return 0
}

# URL-encode (peer ids contain /, +, =). python3 is fine — only jq is banned.
urlencode() {
    printf '%s' "$1" | python3 -c "import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.read()), end='')" 2>/dev/null || printf '%s' "$1"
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

# ── Backward-compatible helpers (used by the mesh/multi-client rigs) ─────────
# The rigs (mesh_server_test.sh, multi_client_test.sh, etc.) were written
# against the original request/assert API.  These thin, jq-free wrappers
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

# refresh_session — force a new login + CSRF token when a mid-suite request
# comes back 401 (common under parallel stress when cookies expire).
refresh_session() {
    rm -f "$CSRF_TOKEN_FILE"
    local waited=0 limit="${REFRESH_DASHBOARD_WAIT:-90}"
    while [ "$waited" -lt "$limit" ]; do
        local code
        code=$(curl "${CURL_BASE_OPTS[@]}" -o /dev/null -w '%{http_code}' \
            "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")
        [ "$code" = "200" ] && break
        sleep 5
        waited=$((waited + 5))
    done
    authenticate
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
    if [ "$rc" -eq 0 ]; then return 0; else return 1; fi
}

# traffic_weir_available — true when the production image ships the traffic-weir
# binary at /WireGate/traffic-weir (Dockerfile.nonroot rust-builder stage).
traffic_weir_available() {
    check_container && container_exec "[ -x /WireGate/traffic-weir ]"
}

# require_traffic_weir SUITE_LABEL — fail fast when the binary is missing instead
# of skipping rate-limit/weir coverage (production image always includes it).
require_traffic_weir() {
    local label="${1:-traffic-weir}"
    if traffic_weir_available; then
        return 0
    fi
    test_fail "$label" "traffic-weir binary absent in ${WIREGATE_CONTAINER} (rebuild Dockerfile.nonroot)"
    return 1
}

# ── Live stack lifecycle (docker compose) ────────────────────────────────────
# compose — run a docker compose subcommand against the merged base+test files,
# always from the repo root so relative paths in the compose files resolve.
compose() {
    ( cd "$ROOT_DIR" && docker compose "${WG_COMPOSE_FILES[@]}" "$@" )
}

# compose_up — bring up the live stack (+ test sidecars).  Builds the image so
# tests always run against current sources, exactly as the production image
# ships.  Extra args are passed through (e.g. service names, --no-build).
# When COMPOSE_PROFILES includes ``mesh``, waits for wiregate-node-b as well.
# ci_disk_guard — emergency-only reclaim before a compose build in CI.
# preflight:disk keeps the volume healthy at pipeline start; this catches a
# host that filled up mid-pipeline (ENOSPC makes redis/postgres unhealthy and
# aborts the stack bring-up).  Keep recent layers when the Docker version
# supports --keep-storage so the rebuild stays incremental.
ci_disk_guard() {
    [ -n "${CI:-}" ] || return 0
    command -v docker >/dev/null 2>&1 || return 0
    local usage
    usage=$(df -Pk "$ROOT_DIR" 2>/dev/null | awk 'NR==2 {gsub("%",""); print $5}')
    [ -n "$usage" ] || return 0
    if [ "$usage" -ge 85 ]; then
        echo "Disk ${usage}% full — trimming stale build cache before compose build" >&2
        docker builder prune -af --keep-storage 6GB >/dev/null 2>&1 || \
            docker builder prune -af >/dev/null 2>&1 || true
        docker image prune -af >/dev/null 2>&1 || true
        docker container prune -f >/dev/null 2>&1 || true
        df -h "$ROOT_DIR" 2>/dev/null | tail -1 >&2 || true
    fi
}

compose_up() {
    echo "=== Bringing up live WireGate stack (docker compose) ==="
    [ -n "${DASHBOARD_TYPE:-}" ] && echo "    DASHBOARD_TYPE=${DASHBOARD_TYPE}"
    # Never trust an existing wiregate:prod tag on a self-hosted runner: it may
    # have been left by a previous pipeline, and compose jobs with
    # `needs: build:docker (optional)` can start before THIS pipeline's image
    # is ready.  Rebuilding here is cheap when layers are cached, and it is the
    # only way to guarantee the suite exercises the commit under test.  (The
    # old "skip the rebuild in CI" shortcut silently tested stale binaries.)
    if [ -n "${CI:-}" ]; then
        ci_disk_guard
        compose build wiregate
        compose up -d "$@"
    else
        compose up -d --build "$@"
    fi
    if [[ "${COMPOSE_PROFILES:-}" == *mesh* ]]; then
        compose_wait_service_healthy "$WG_NODE_B_CONTAINER" 300 || \
            echo -e "${YELLOW}node-b not healthy — mesh cross-node tests may skip/fail.${NC}" >&2
    fi
}

# wg_container_liveness — one-line classification of a dashboard that stopped
# answering.  A process that is still "running" while /api/health times out is
# frozen-but-alive (event loop wedged), not a crash.  OOM and exit are separate.
wg_container_liveness() {
    local c="${WIREGATE_CONTAINER:-wiregate}" running status oom
    if ! docker inspect "$c" >/dev/null 2>&1; then
        echo "container-missing"
        return 0
    fi
    running="$(docker inspect -f '{{.State.Running}}' "$c" 2>/dev/null || echo false)"
    status="$(docker inspect -f '{{.State.Status}}' "$c" 2>/dev/null || echo unknown)"
    oom="$(docker inspect -f '{{.State.OOMKilled}}' "$c" 2>/dev/null || echo false)"
    if [ "$oom" = "true" ]; then
        echo "oom-killed"
    elif [ "$running" = "true" ] && [ "$status" = "running" ]; then
        echo "frozen-but-alive"
    else
        echo "container-down status=${status}"
    fi
}

# wg_capture_forensics [LABEL] — snapshot the wiregate container's dying
# moments BEFORE any teardown removes the evidence: state/OOMKilled/exit code
# plus a log tail.  Best-effort: never fails the caller; output lands in
# $WG_TEST_RESULTS_DIR/logs (picked up by the CI artifacts globs) and mirrors
# to stderr so the trace carries the headline facts.
wg_capture_forensics() {
    local label="${1:-failure}" file dir verdict
    dir="${WG_TEST_RESULTS_DIR:-${ROOT_DIR:-.}/test-results}/logs"
    mkdir -p "$dir" 2>/dev/null || return 0
    verdict="$(wg_container_liveness)"
    file="${dir}/container-forensics-$(printf '%s' "$label" | tr -c 'A-Za-z0-9._-' '_').log"
    {
        echo "=== wiregate container forensics (${label}) — $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
        echo "liveness=${verdict}"
        if docker inspect "${WIREGATE_CONTAINER:-wiregate}" >/dev/null 2>&1; then
            docker inspect -f 'status={{.State.Status}} running={{.State.Running}} OOMKilled={{.State.OOMKilled}} exitCode={{.State.ExitCode}} startedAt={{.State.StartedAt}}' \
                "${WIREGATE_CONTAINER:-wiregate}"
            echo "--- docker logs (tail 200) ---"
            docker logs --tail 200 "${WIREGATE_CONTAINER:-wiregate}" 2>&1 || true
        else
            echo "container ${WIREGATE_CONTAINER:-wiregate} not found (already removed?)"
            docker ps -a --format '{{.Names}}\t{{.Status}}' 2>/dev/null | grep -i wiregate || true
        fi
    } >"$file" 2>&1 || true
    echo "=== wiregate forensics (${label}) liveness=${verdict} saved → $file ===" >&2
    tail -n 40 "$file" >&2 2>/dev/null || true
}

# Background health probe.  Distinguishes a wedged event loop (container still
# running, health timing out) from a dead container, and writes
# test-results/logs/health-watchdog.log plus a forensics snapshot the first
# time the dashboard stays down.  Started once the stack is healthy; stopped
# by compose_down so the probe cannot outlive the job.
_wg_health_watch_loop() {
    local consecutive=0 reported=0 code kind
    local strikes="${WG_HEALTH_WATCH_STRIKES:-3}"
    local interval="${WG_HEALTH_WATCH_INTERVAL:-15}"
    while true; do
        sleep "$interval" || return 0
        code="$(curl "${CURL_BASE_OPTS[@]}" --max-time 5 -o /dev/null -w '%{http_code}' \
            "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")"
        if [ "$code" = "200" ]; then
            consecutive=0
            reported=0
            continue
        fi
        consecutive=$((consecutive + 1))
        if [ "$consecutive" -lt "$strikes" ] || [ "$reported" = 1 ]; then
            continue
        fi
        reported=1
        kind="$(wg_container_liveness)"
        echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) HTTP ${code} after ${consecutive} misses — ${kind}"
        wg_capture_forensics "watchdog-${kind}" || true
    done
}

wg_health_watch_start() {
    if [ -n "${WG_HEALTH_WATCH_PID:-}" ] && kill -0 "$WG_HEALTH_WATCH_PID" 2>/dev/null; then
        return 0
    fi
    local dir="${WG_TEST_RESULTS_DIR:-${ROOT_DIR:-.}/test-results}/logs"
    mkdir -p "$dir" 2>/dev/null || return 0
    _wg_health_watch_loop >>"${dir}/health-watchdog.log" 2>&1 &
    WG_HEALTH_WATCH_PID=$!
    echo "[watchdog] health probe pid=${WG_HEALTH_WATCH_PID} → ${dir}/health-watchdog.log"
}

wg_health_watch_stop() {
    if [ -n "${WG_HEALTH_WATCH_PID:-}" ] && kill -0 "$WG_HEALTH_WATCH_PID" 2>/dev/null; then
        kill "$WG_HEALTH_WATCH_PID" 2>/dev/null || true
        wait "$WG_HEALTH_WATCH_PID" 2>/dev/null || true
    fi
    WG_HEALTH_WATCH_PID=""
}

# compose_health_wait_seconds [mode] — timeout for compose_wait_healthy after
# bring-up or a dashboard-mode recreate.  Scale mode needs Postgres/Redis sync
# and can exceed the simple-mode budget; callers may override via WG_HEALTH_WAIT.
compose_health_wait_seconds() {
    local mode="${1:-${DASHBOARD_TYPE:-simple}}"
    if [ -n "${WG_HEALTH_WAIT:-}" ]; then
        echo "$WG_HEALTH_WAIT"
        return 0
    fi
    case "$mode" in
        scale) echo "${WG_HEALTH_WAIT_SCALE:-360}" ;;
        *)     echo "${WG_HEALTH_WAIT_SIMPLE:-180}" ;;
    esac
}

# compose_wait_healthy [timeout_seconds] — block until /api/health is 200 on
# the live dashboard.  Dumps the wiregate service log on timeout.
compose_wait_healthy() {
    local timeout="${1:-$(compose_health_wait_seconds)}"
    local waited=0 code
    echo "Waiting for WireGate to become healthy at ${TEST_APP_URL} (timeout ${timeout}s)..."
    while [ "$waited" -lt "$timeout" ]; do
        code=$(curl "${CURL_BASE_OPTS[@]}" -o /dev/null -w '%{http_code}' \
            "${TEST_APP_URL}/api/health" 2>/dev/null || echo "000")
        if [ "$code" = "200" ]; then
            echo -e "${GREEN}WireGate is healthy${NC} (after ${waited}s)"
            wg_health_watch_start
            return 0
        fi
        sleep 2
        waited=$((waited + 2))
    done
    echo -e "${RED}WireGate did not become healthy within ${timeout}s${NC}" >&2
    # Dump the health endpoint response body so we can see WHY (503 vs 500, etc.)
    echo "--- /api/health response ---" >&2
    local health_body health_code
    health_body=$(curl "${CURL_BASE_OPTS[@]}" -s -w '\n%{http_code}' \
        "${TEST_APP_URL}/api/health" 2>/dev/null || echo "curl-failed")
    health_code=$(echo "$health_body" | tail -1)
    health_body=$(echo "$health_body" | sed '$d')
    echo "  HTTP $health_code: $health_body" >&2
    echo "--- Recent wiregate service logs ---" >&2
    compose logs --tail 40 wiregate >&2 2>&1 || true
    wg_capture_forensics "startup-unhealthy"
    return 1
}

# compose_wait_service_healthy NAME [timeout_seconds] — block until the named
# container reports a healthy docker healthcheck.  Used for the infra sidecars
# (Mailpit/OpenLDAP) which carry healthchecks in docker-compose.test.yml, so the
# infra suite never races their initial seeding.
compose_wait_service_healthy() {
    local name="$1" timeout="${2:-90}" waited=0 status
    echo "Waiting for ${name} to become healthy (timeout ${timeout}s)..."
    while [ "$waited" -lt "$timeout" ]; do
        status=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name" 2>/dev/null || echo "missing")
        case "$status" in
            healthy)
                echo -e "${GREEN}${name} is healthy${NC} (after ${waited}s)"
                return 0
                ;;
            missing)
                echo -e "${YELLOW}${name} not found${NC}" >&2
                return 1
                ;;
            none)
                # No healthcheck defined; treat "running" as ready.
                if docker ps --format '{{.Names}}' | grep -q "^${name}$"; then
                    return 0
                fi
                ;;
        esac
        sleep 2
        waited=$((waited + 2))
    done
    echo -e "${RED}${name} did not become healthy within ${timeout}s${NC}" >&2
    return 1
}

# compose_recreate_wiregate — restart only the dashboard container with the
# current DASHBOARD_TYPE (used when run_all_tests.sh switches simple ↔ scale).
compose_recreate_wiregate() {
    echo "=== Recreating wiregate (DASHBOARD_TYPE=${DASHBOARD_TYPE:-simple}) ==="
    compose up -d --force-recreate --no-deps wiregate
}

# compose_ensure_test_sidecars — keep API proxy + test fixtures running after a
# wiregate-only recreate (mode switch) or heavy async benchmark (socat blip).
compose_ensure_test_sidecars() {
    local -a services=(dashboard-proxy)
    if [ "${TEST_INFRA:-0}" = "1" ]; then
        services+=(test-client mailpit ldap)
    else
        services+=(test-client)
    fi
    compose up -d "${services[@]}"
}

# compose_capture_debug_logs TAG — snapshot container logs and process state
# for post-mortem debugging.  Writes under ${WG_TEST_RESULTS_DIR}/logs/.
compose_capture_debug_logs() {
    local tag="${1:-unknown}"
    local dir="${WG_TEST_RESULTS_DIR}/logs"
    mkdir -p "$dir"

    # WireGate application logs (uvicorn, wiregate.sh, tor, etc.)
    compose logs --tail 300 wiregate > "${dir}/compose_wiregate_${tag}.log" 2>&1 || true

    # dashboard-proxy (socat TLS terminator — the thing that gives TLS EOF)
    compose logs --tail 100 dashboard-proxy > "${dir}/compose_dashboard_proxy_${tag}.log" 2>&1 || true

    # Backing services — if Postgres/Redis die, the API dies too
    compose logs --tail 50 postgres > "${dir}/compose_postgres_${tag}.log" 2>&1 || true
    compose logs --tail 50 redis > "${dir}/compose_redis_${tag}.log" 2>&1 || true

    # Process liveness inside the wiregate container
    if check_container; then
        {
            echo "=== ps aux ==="
            docker exec "$WIREGATE_CONTAINER" ps aux 2>/dev/null || echo "(ps failed)"
            echo ""
            echo "=== dashboard.pid ==="
            docker exec "$WIREGATE_CONTAINER" cat /WireGate/dashboard.pid 2>/dev/null || echo "(no pid file)"
            echo ""
            echo "=== ss -tlnp ==="
            docker exec "$WIREGATE_CONTAINER" sh -c "ss -tlnp 2>/dev/null || netstat -tlnp 2>/dev/null" || echo "(netstat failed)"
        } >> "${dir}/compose_process_state_${tag}.log" 2>&1
    fi

    echo "[captured debug logs with tag=${tag}]" >&2
}

# compose_down — tear the whole stack down.  NOT called automatically by the
# runner (the stack is left up by default); invoke explicitly or via the
# WG_TEARDOWN=1 convenience hook in a suite's cleanup.
compose_down() {
    wg_health_watch_stop
    echo "Tearing down the live WireGate stack..."
    compose down -v --remove-orphans 2>/dev/null || compose down --remove-orphans 2>/dev/null || true
}

# test_random_subnet_octet [MAX] — generate a random octet (1..MAX, default 254)
# suitable for use in a /24 subnet address.  The result is a plain integer so
# callers can construct e.g. "10.${octet}.0.1/24".
test_random_subnet_octet() {
    local max="${1:-254}"
    # Parallel hammer assigns WG_TEST_SUBNET_OCTET per runner so 10.x.0.0/24 never collides.
    if [ -n "${WG_TEST_SUBNET_OCTET:-}" ]; then
        local octet="$WG_TEST_SUBNET_OCTET"
        [ "$octet" -lt 1 ] && octet=1
        [ "$octet" -gt "$max" ] && octet="$max"
        echo "$octet"
        return
    fi
    # ${BASHPID:-$$} differs per parallel subshell; avoids $(date +%s) collisions in sequential runs.
    echo $(( 1 + ( (RANDOM + ${BASHPID:-$$}) % max ) ))
}

# Ports claimed by this test process. Must be a file (not a shell variable):
# suites call $(test_pick_free_listen_port …) which runs in a subshell, so
# in-memory mutations would be discarded. $$ is the suite PID when helpers
# are sourced, so each parallel hammer runner gets its own claim file.
WG_TEST_PORT_CLAIM_FILE="${WG_TEST_PORT_CLAIM_FILE:-/tmp/wg_claimed_listen_ports.$$}"

# test_pick_free_listen_port MIN MAX — return the first UDP port in [MIN,MAX] not
# already assigned to a configuration (queries the live API via last HTTP_BODY)
# and not already claimed by this shell.
#
# getConfigurations returns snake_case "listen_port":"4430"; detail endpoints
# return PascalCase "ListenPort":51820. Match both, with optional quotes.
test_pick_free_listen_port() {
    local min="$1" max="$2" used candidate
    used="$(printf '%s' "${HTTP_BODY:-}" \
        | grep -oE '"(ListenPort|listen_port)"[[:space:]]*:[[:space:]]*"?[0-9]+"?' \
        | grep -oE '[0-9]+' || true)"
    if [ -f "$WG_TEST_PORT_CLAIM_FILE" ]; then
        used="$(printf '%s\n%s\n' "$used" "$(cat "$WG_TEST_PORT_CLAIM_FILE" 2>/dev/null || true)")"
    fi
    for candidate in $(seq "$min" "$max"); do
        if ! printf '%s\n' "$used" | grep -qx "$candidate"; then
            printf '%s\n' "$candidate" >> "$WG_TEST_PORT_CLAIM_FILE"
            printf '%s' "$candidate"
            return 0
        fi
    done
    candidate=$(( min + (${BASHPID:-$$} % (max - min + 1)) ))
    printf '%s\n' "$candidate" >> "$WG_TEST_PORT_CLAIM_FILE"
    printf '%s' "$candidate"
}

# test_pick_free_ipv4_subnet [OCTET_MIN] [OCTET_MAX] — pick 10.OCTET.0.1/24 not
# already used by an existing configuration (uses last HTTP_BODY from getConfigurations).
test_pick_free_ipv4_subnet() {
    local min="${1:-1}" max="${2:-254}" used attempt octet addr
    if [ -n "${WG_TEST_SUBNET_OCTET:-}" ]; then
        printf '10.%s.0.1/24' "$WG_TEST_SUBNET_OCTET"
        return 0
    fi
    # getConfigurations uses "address"; detail payloads use "Address".
    used="$(printf '%s' "${HTTP_BODY:-}" \
        | grep -oE '"(Address|address)"[[:space:]]*:[[:space:]]*"[^"]+"' \
        | sed -E 's/.*"([^"]+)"/\1/' | cut -d, -f1 | tr -d ' ' || true)"
    for attempt in $(seq 1 80); do
        octet=$(( min + ( (RANDOM + ${BASHPID:-$$} + attempt) % (max - min + 1) ) ))
        addr="10.${octet}.0.1/24"
        if ! printf '%s\n' "$used" | grep -qxF "$addr"; then
            printf '%s' "$addr"
            return 0
        fi
    done
    addr="10.$((200 + ${BASHPID:-$$} % 54)).$((1 + RANDOM % 253)).1/24"
    printf '%s' "$addr"
}

# ── WireGuard client sidecar helpers (docker exec into wiregate-test-client) ──
client_running() {
    docker ps --format '{{.Names}}' 2>/dev/null | grep -q "^${WG_TEST_CLIENT}$"
}

# client_exec CMD — run CMD inside the WireGuard client sidecar.
# Runs as root: the sidecar image sets USER wiregate, but tunnel/ICMP
# operations (wg-quick, ping with raw sockets) need root.  The sidecar is a
# test fixture, not a security boundary, so elevating here is intentional.
client_exec() {
    docker exec -u root "$WG_TEST_CLIENT" sh -c "$1"
}

# client_genkey / client_pubkey — WireGuard keypair generation in the sidecar
# (which ships wireguard-tools), so the host needs no wg binary.
client_genkey() {
    docker exec "$WG_TEST_CLIENT" wg genkey 2>/dev/null
}
client_pubkey() {
    printf '%s' "$1" | docker exec -i "$WG_TEST_CLIENT" wg pubkey 2>/dev/null
}

# client_wg_up CONF_TEXT [IFACE] — write a wg config into the sidecar and bring
# the tunnel up.  Uses wg-quick when resolvconf is available; otherwise brings
# the interface up manually (the prod image has no openresolv/resolvconf).
client_wg_up() {
    local conf="$1" iface="${2:-wg0}"
    printf '%s\n' "$conf" | docker exec -i -u root "$WG_TEST_CLIENT" \
        sh -c "cat > /etc/wireguard/${iface}.conf && chmod 600 /etc/wireguard/${iface}.conf"
    docker exec -u root "$WG_TEST_CLIENT" sh -c "
        set -e
        ip link del dev ${iface} 2>/dev/null || true
        if command -v resolvconf >/dev/null 2>&1; then
            wg-quick up ${iface}
        else
            ip link add dev ${iface} type wireguard
            # wg setconf only accepts wg(8) keys — strip wg-quick-only lines.
            wg_stripped="/tmp/${iface}.wg-setconf"
            awk '
                /^\[/{print; next}
                /^[[:space:]]*(Address|DNS|MTU|Table|PreUp|PostUp|PreDown|PostDown|SaveConfig)/ {next}
                /^[[:space:]]*$/ {next}
                {print}
            ' "/etc/wireguard/${iface}.conf" > "\$wg_stripped"
            wg setconf ${iface} "\$wg_stripped"
            rm -f "\$wg_stripped"
            addr=\$(awk -F' = ' '/^Address/ {print \$2; exit}' /etc/wireguard/${iface}.conf | cut -d, -f1 | tr -d ' ')
            mtu=\$(awk -F' = ' '/^MTU/ {print \$2; exit}' /etc/wireguard/${iface}.conf | tr -d ' ')
            [ -n \"\$addr\" ] && ip -4 address add \"\$addr\" dev ${iface}
            [ -n \"\$mtu\" ] && ip link set mtu \"\$mtu\" dev ${iface}
            ip link set up dev ${iface}
            # wg-quick normally installs AllowedIPs routes; mirror that here.
            awk -F' = ' '/^AllowedIPs/ {
                gsub(/ /, \"\", \$2)
                n = split(\$2, a, \",\")
                for (i = 1; i <= n; i++) if (a[i] != \"\") print a[i]
            }' \"/etc/wireguard/${iface}.conf\" | while read -r cidr; do
                ip -4 route add \"\$cidr\" dev ${iface} 2>/dev/null || true
            done
        fi
    "
}

# client_wg_down [IFACE] — best-effort tunnel teardown.
client_wg_down() {
    local iface="${1:-wg0}"
    docker exec -u root "$WG_TEST_CLIENT" sh -c "
        if command -v resolvconf >/dev/null 2>&1; then
            wg-quick down ${iface} 2>/dev/null || true
        else
            ip link del dev ${iface} 2>/dev/null || true
        fi
    "
}

# client_wg_show [IFACE] — raw `wg show` output from the sidecar.
client_wg_show() {
    local iface="${1:-wg0}"
    docker exec -u root "$WG_TEST_CLIENT" wg show "$iface" 2>/dev/null || true
}

# client_handshake_ok [IFACE] — true once the tunnel has a latest handshake.
client_handshake_ok() {
    client_wg_show "$1" | grep -q "latest handshake"
}

# ── Test infrastructure sidecar: Mailpit (real SMTP) ────────────────────────
# Mailpit (docker-compose.test.yml) is a real SMTP server with an HTTP API.
# WireGate points its Email/* settings at it and completes a real SMTP
# transaction; the HTTP API then lets the suite verify the message actually
# arrived (subject/body match).  The container is owned by compose, so there is
# no start/stop helper here — only the verification query below.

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
# A real OpenLDAP server (docker-compose.test.yml) seeded with an admin, a
# users OU and one test account, so /api/testLDAPConnection, settings
# round-trips and LDAP login through /api/authenticate exercise the real ldap3
# bind/search/login path.  The container is owned by compose; the infra suite
# only needs the WG_LDAP_* configuration above to build its request payloads.

# ── Reporting ────────────────────────────────────────────────────────────────
_json_escape() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

# json_string_literal TEXT — emit a JSON string value (quoted, with escapes).
# jq-free helper for embedding multi-line file contents in API payloads.
json_string_literal() {
    awk 'BEGIN{ors=""; printf "\""} {
        gsub(/\\/,"\\\\"); gsub(/"/,"\\\"");
        if (NR>1) printf "\\n";
        printf "%s", $0
    } END{printf "\""}' <<< "$1"
}

# resolve_7z — print a 7z command prefix, or return 1 when unavailable.
# Falls back to a throwaway p7zip container when the host has docker but no 7z.
resolve_7z() {
    if command -v 7z >/dev/null 2>&1; then
        printf '%s' "7z"
        return 0
    fi
    if command -v 7za >/dev/null 2>&1; then
        printf '%s' "7za"
        return 0
    fi
    if command -v docker >/dev/null 2>&1; then
        printf '%s' "docker run --rm -v /tmp:/tmp p7zip/p7zip 7z"
        return 0
    fi
    return 1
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
        "$WG_TEST_RESULTS_DIR/api-tests-${SUITE_NAME}.json" || true
    print_summary "$label"
}
