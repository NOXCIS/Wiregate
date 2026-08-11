#!/bin/bash
# =============================================================================
# WireGate Cloudflare Zero Trust client relay
# =============================================================================
#
# Runs the wg-tcp-tunnel client in front of a Cloudflare Zero Trust `tcp://`
# ingress so WireGuard/AmneziaWG peers can reach a wg-tcp-tunnel server whose
# raw TCP port is only reachable through Cloudflare.
#
# Two modes:
#
#   native (default)   — wg-tcp-tunnel --web-socket --tls dials the Cloudflare
#                        hostname DIRECTLY (validated against a live tunnel:
#                        the edge accepts a plain RFC 6455 upgrade with binary
#                        frames; TLS is required on port 443). No cloudflared
#                        needed on the client machine.
#   cloudflared        — cloudflared access tcp ... -> local relay port ->
#                        wg-tcp-tunnel client. Required only for hostnames
#                        whose Access policy uses the interactive SSO browser
#                        flow (or as a fallback if the edge behaviour changes).
#
# Inputs (in priority order):
#   1. A generated peer config fragment (--peer-config <file>) carrying the
#      WgTcpTunnel* / WgTcpTunnelCloudflare* keys emitted by WireGate's Peer.py.
#   2. Environment variables (see defaults below).
#
# Canonical peer-config keys parsed (emitted by Src/wiregate/modules/CORE/Peer.py):
#   WgTcpTunnelCloudflareHostname         -> CF_ACCESS_HOSTNAME
#   WgTcpTunnelCloudflarePort             -> CF_ACCESS_PORT (dial target, native mode)
#   WgTcpTunnelCloudflareServiceTokenId   -> CF_SERVICE_TOKEN_ID
#   WgTcpTunnelCloudflareServiceTokenSecret -> CF_SERVICE_TOKEN_SECRET
#   WgTcpTunnelTcpPort                    -> CF_ACCESS_RELAY_PORT (cloudflared
#                                            local listener; per-config unique)
#   WgTcpTunnelUdpPort                    -> WGTT_ROUTING_ID (2-byte routing id
#                                            for shared/routing-mode servers)
#
# Secrets: WireGate's server never stores the Access service-token secret, so
# it can only arrive via environment (CF_SERVICE_TOKEN_SECRET) — never through
# the generated peer config. cloudflared itself takes --service-token-* on its
# own argv (its interface); this script never accepts tokens on its own argv.
#
# Systemd: Type=oneshot, RemainAfterExit=yes, ExecStart=.../cloudflare-relay.sh
# start, ExecStop=.../cloudflare-relay.sh stop. A foreground run reacts to
# SIGTERM/SIGINT by stopping both children and removing PID files.
#
# Exit codes: 0 success, 1 usage/config error, 2 runtime error.
# =============================================================================
set -u
set -o pipefail

# --- Configuration ----------------------------------------------------------
CF_ACCESS_HOSTNAME="${CF_ACCESS_HOSTNAME:-}"
CF_ACCESS_PORT="${CF_ACCESS_PORT:-443}"
CF_ACCESS_RELAY_PORT="${CF_ACCESS_RELAY_PORT:-51821}"   # cloudflared local listener
WGTT_LOCAL_UDP="${WGTT_LOCAL_UDP:-51820}"               # UDP port the peer config targets
WGTT_ROUTING_ID="${WGTT_ROUTING_ID:-}"                  # 2-byte routing id for shared servers
WGTT_RELAY_TARGET="${WGTT_RELAY_TARGET:-}"              # default resolved at use time
WGTT_TCP_KEEP_ALIVE="${WGTT_TCP_KEEP_ALIVE:-30}"
WGTT_CF_ACCESS_TOKEN="${WGTT_CF_ACCESS_TOKEN:-}"        # Access service-token JWT (native mode)
CF_SERVICE_TOKEN_ID="${CF_SERVICE_TOKEN_ID:-}"          # cloudflared mode only
CF_SERVICE_TOKEN_SECRET="${CF_SERVICE_TOKEN_SECRET:-}"  # cloudflared mode only
CF_RELAY_MODE="${CF_RELAY_MODE:-native}"                # native | cloudflared
CF_RELAY_STATE_DIR="${CF_RELAY_STATE_DIR:-${XDG_RUNTIME_DIR:-${HOME:-/tmp}/cache}/wiregate-cf-relay}"
CF_RELAY_LOG_DIR="${CF_RELAY_LOG_DIR:-$CF_RELAY_STATE_DIR}"
WGTT_BIN="${WGTT_BIN:-wg-tcp-tunnel}"
CLOUDFLARED_BIN="${CLOUDFLARED_BIN:-cloudflared}"
PEER_CONFIG=""

# --- Helpers -----------------------------------------------------------------
log() { printf '%s\n' "[cloudflare-relay] $*"; }
die() { printf 'cloudflare-relay: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<EOF
Usage: $0 [--native|--cloudflared] [--peer-config <file>] <start|stop|status>

Modes:
  --native (default)   wg-tcp-tunnel dials the Cloudflare hostname directly
                       (WSS). Set WGTT_CF_ACCESS_TOKEN (or the service-token
                       id+secret pair) for Access-gated hostnames.
  --cloudflared        cloudflared access tcp + wg-tcp-tunnel via local relay.

Environment:
  CF_ACCESS_HOSTNAME       Cloudflare public hostname (e.g. wg.example.com)
  CF_ACCESS_PORT           port to dial (default 443)
  WGTT_LOCAL_UDP           local UDP port the WireGuard client targets (51820)
  WGTT_ROUTING_ID          UDP port id for shared/routing-mode servers (optional)
  WGTT_CF_ACCESS_TOKEN     Access service-token JWT (native mode, Access-gated)
  CF_SERVICE_TOKEN_ID/SECRET  service-token auth, cloudflared mode (secret via
                           env only — never in the generated peer config)
  WGTT_BIN / CLOUDFLARED_BIN  binary paths
EOF
}

trim() {
    local v="$1"
    v="${v#"${v%%[![:space:]]*}"}"       # strip leading whitespace
    v="${v%"${v##*[![:space:]]}"}"       # strip trailing whitespace
    printf '%s' "$v"
}

# --- Peer config parsing ------------------------------------------------------
# WireGate's Peer.py emits keys like:
#   WgTcpTunnel = true
#   WgTcpTunnelTcpPort = 4434
#   WgTcpTunnelUdpPort = 4430
#   WgTcpTunnelWebSocket = true
#   WgTcpTunnelCloudflareHostname = wg.example.com
#   WgTcpTunnelCloudflarePort = 443
#   WgTcpTunnelCloudflareServiceTokenId = <id>
# This parses the ones the relay needs and fills the env-backed defaults.
parse_peer_config() {
    local file="$1" line key val
    [ -f "$file" ] || die "peer config not found: $file"
    while IFS= read -r line; do
        line="${line%%#*}"                       # strip comments
        [ -z "$line" ] && continue
        key="${line%%=*}"
        key="${key// /}"
        val="$(trim "${line#*=}")"
        case "$key" in
            WgTcpTunnelCloudflareHostname)       CF_ACCESS_HOSTNAME="$val" ;;
            WgTcpTunnelCloudflarePort)           CF_ACCESS_PORT="$val" ;;
            WgTcpTunnelCloudflareServiceTokenId) CF_SERVICE_TOKEN_ID="$val" ;;
            WgTcpTunnelCloudflareServiceTokenSecret) CF_SERVICE_TOKEN_SECRET="$val" ;;
            WgTcpTunnelUdpPort)                  WGTT_ROUTING_ID="$val" ;;
            WgTcpTunnelTcpPort)                  CF_ACCESS_RELAY_PORT="$val" ;;
        esac
    done < "$file"
}

# --- Mode selection -------------------------------------------------------------
select_mode() {
    if [ "$CF_RELAY_MODE" != "native" ] && [ "$CF_RELAY_MODE" != "cloudflared" ]; then
        die "CF_RELAY_MODE must be 'native' or 'cloudflared' (got '$CF_RELAY_MODE')"
    fi
    if [ -z "$CF_ACCESS_HOSTNAME" ]; then
        die "CF_ACCESS_HOSTNAME is required (or pass --peer-config with WgTcpTunnelCloudflareHostname)"
    fi
    case "$CF_ACCESS_PORT" in
        ''|*[!0-9]*) die "CF_ACCESS_PORT must be numeric (got '$CF_ACCESS_PORT')" ;;
    esac
    case "$CF_ACCESS_RELAY_PORT" in
        ''|*[!0-9]*) die "CF_ACCESS_RELAY_PORT must be numeric (got '$CF_ACCESS_RELAY_PORT')" ;;
    esac
    case "$WGTT_LOCAL_UDP" in
        ''|*[!0-9]*) die "WGTT_LOCAL_UDP must be numeric (got '$WGTT_LOCAL_UDP')" ;;
    esac
    mkdir -p "$CF_RELAY_STATE_DIR" "$CF_RELAY_LOG_DIR" || die "cannot create state dirs"
}

check_binaries() {
    if ! command -v "$WGTT_BIN" >/dev/null 2>&1; then
        die "wg-tcp-tunnel binary not found in PATH (set WGTT_BIN)"
    fi
    if [ "$CF_RELAY_MODE" = "cloudflared" ] && ! command -v "$CLOUDFLARED_BIN" >/dev/null 2>&1; then
        die "cloudflared binary not found in PATH (mode=cloudflared). Install from https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"
    fi
}

pid_file() { printf '%s/%s.pid' "$CF_RELAY_STATE_DIR" "$1"; }
log_file() { printf '%s/%s.log' "$CF_RELAY_LOG_DIR" "$1"; }

read_pid() { cat "$1" 2>/dev/null || true; }

# Process identity guard: only signal a pid that is still running one of OUR
# binaries. A stale PID file can otherwise point at an unrelated reused PID.
pid_is_ours() {
    local pid="$1" comm
    comm="$(ps -p "$pid" -o comm= 2>/dev/null | tr -d ' ')"
    [ -n "$comm" ] || return 1
    case "$comm" in
        "$(basename "$WGTT_BIN")"|"$(basename "$CLOUDFLARED_BIN")") return 0 ;;
    esac
    return 1
}

pid_alive() {
    local pid
    pid="$(read_pid "$1")"
    [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && pid_is_ours "$pid"
}

wait_for_port() {
    local host="$1" port="$2" tries="${3:-30}"
    for _ in $(seq 1 "$tries"); do
        if timeout 1 bash -c "exec 3<>/dev/tcp/$host/$port" 2>/dev/null; then
            return 0
        fi
        sleep 1
    done
    return 1
}

stop_process() {
    local pid="$1" name="$2" comm
    [ -z "$pid" ] && return 0
    if ! kill -0 "$pid" 2>/dev/null; then
        log "$name not running (pid $pid)"
        return 0
    fi
    if ! pid_is_ours "$pid"; then
        comm="$(ps -p "$pid" -o comm= 2>/dev/null | tr -d ' ')"
        log "pid $pid no longer owned by $name (now: ${comm:-unknown}); refusing to signal"
        return 1
    fi
    kill -TERM "$pid" 2>/dev/null || true
    for _ in 1 2 3 4 5; do
        kill -0 "$pid" 2>/dev/null || { log "stopped $name (pid $pid)"; return 0; }
        sleep 1
    done
    kill -KILL "$pid" 2>/dev/null || true
    log "force-stopped $name (pid $pid)"
}

# --- cloudflared mode ------------------------------------------------------------
start_cloudflared() {
    local args=(access tcp --hostname "$CF_ACCESS_HOSTNAME" --url "127.0.0.1:$CF_ACCESS_RELAY_PORT" --no-autoupdate)
    if [ -n "$CF_SERVICE_TOKEN_ID" ] && [ -n "$CF_SERVICE_TOKEN_SECRET" ]; then
        args+=(--service-token-id "$CF_SERVICE_TOKEN_ID" --service-token-secret "$CF_SERVICE_TOKEN_SECRET")
    fi
    # cloudflared requires the service token on its own argv; keep it out of
    # our logs (the wg-tcp-tunnel start line is redacted below, and the
    # cloudflared child argv is never logged here).
    nohup "$CLOUDFLARED_BIN" "${args[@]}" >>"$(log_file cloudflared)" 2>&1 &
    printf '%s\n' "$!" >"$(pid_file cloudflared)"
    if ! wait_for_port 127.0.0.1 "$CF_ACCESS_RELAY_PORT" 45; then
        log "cloudflared did not open relay port 127.0.0.1:$CF_ACCESS_RELAY_PORT (see $(log_file cloudflared))"
        stop_process "$!" cloudflared
        rm -f "$(pid_file cloudflared)"
        return 1
    fi
    log "cloudflared relay listening on 127.0.0.1:$CF_ACCESS_RELAY_PORT -> $CF_ACCESS_HOSTNAME"
}

# --- wg-tcp-tunnel client ----------------------------------------------------------
# Substitute any Access token so it never lands in our stdout/log.
redact_args() {
    local arg out=""
    for arg in "$@"; do
        if [ -n "$WGTT_CF_ACCESS_TOKEN" ]; then
            arg="${arg//$WGTT_CF_ACCESS_TOKEN/***}"
        fi
        out="$out $arg"
    done
    printf '%s' "${out# }"
}

start_wgtt() {
    local args=( -U "127.0.0.1:$WGTT_LOCAL_UDP" --tcp-keep-alive "$WGTT_TCP_KEEP_ALIVE" )
    if [ "$CF_RELAY_MODE" = "cloudflared" ]; then
        # Resolve the relay target here, not at script load: the peer config
        # may have just set CF_ACCESS_RELAY_PORT.
        args+=(-t "${WGTT_RELAY_TARGET:-127.0.0.1:$CF_ACCESS_RELAY_PORT}")
    else
        args+=(-t "$CF_ACCESS_HOSTNAME:$CF_ACCESS_PORT" --web-socket --tls)
        if [ -z "$WGTT_CF_ACCESS_TOKEN" ] && [ -n "$CF_SERVICE_TOKEN_ID" ] && [ -n "$CF_SERVICE_TOKEN_SECRET" ]; then
            # Access service-token JWT is <id>.<secret> — same pair cloudflared
            # derives from --service-token-*.
            WGTT_CF_ACCESS_TOKEN="${CF_SERVICE_TOKEN_ID}.${CF_SERVICE_TOKEN_SECRET}"
        fi
        if [ -n "$WGTT_CF_ACCESS_TOKEN" ]; then
            # The token appears in argv (local client only); the dashboard-managed
            # server side never puts secrets in argv.
            args+=(--web-socket-header "cf-access-token: $WGTT_CF_ACCESS_TOKEN")
        fi
    fi
    if [ -n "$WGTT_ROUTING_ID" ]; then
        args+=(-r "$WGTT_ROUTING_ID")
    fi
    log "starting wg-tcp-tunnel: $(redact_args "${args[@]}")"
    nohup "$WGTT_BIN" "${args[@]}" -vv >>"$(log_file wgtt)" 2>&1 &
    printf '%s\n' "$!" >"$(pid_file wgtt)"
    sleep 1
    if ! pid_alive "$(pid_file wgtt)"; then
        log "wg-tcp-tunnel exited immediately (see $(log_file wgtt))"
        rm -f "$(pid_file wgtt)"
        return 1
    fi
    log "wg-tcp-tunnel client listening on 127.0.0.1:$WGTT_LOCAL_UDP"
}

# --- Commands --------------------------------------------------------------------
cmd_start() {
    select_mode
    check_binaries
    if [ "$CF_RELAY_MODE" = "cloudflared" ]; then
        if pid_alive "$(pid_file cloudflared)"; then
            log "cloudflared already running (pid $(read_pid "$(pid_file cloudflared)"))"
        elif ! start_cloudflared; then
            return 2
        fi
    fi
    if pid_alive "$(pid_file wgtt)"; then
        log "wg-tcp-tunnel already running (pid $(read_pid "$(pid_file wgtt)"))"
    elif ! start_wgtt; then
        # Do not leave an orphan cloudflared behind when the client fails.
        if [ "$CF_RELAY_MODE" = "cloudflared" ]; then
            stop_process "$(read_pid "$(pid_file cloudflared)")" cloudflared || true
            rm -f "$(pid_file cloudflared)"
        fi
        return 2
    fi
    log "relay started (mode=$CF_RELAY_MODE hostname=$CF_ACCESS_HOSTNAME)"
}

cmd_stop() {
    local wgtt_pid cf_pid
    wgtt_pid="$(read_pid "$(pid_file wgtt)")"
    cf_pid="$(read_pid "$(pid_file cloudflared)")"
    stop_process "$wgtt_pid" "$(basename "$WGTT_BIN")" || true
    stop_process "$cf_pid" "$(basename "$CLOUDFLARED_BIN")" || true
    rm -f "$(pid_file wgtt)" "$(pid_file cloudflared)"
    log "relay stopped"
}

cmd_status() {
    local wgtt_pid cf_pid
    wgtt_pid="$(read_pid "$(pid_file wgtt)")"
    cf_pid="$(read_pid "$(pid_file cloudflared)")"
    printf 'mode:      %s\n' "$CF_RELAY_MODE"
    printf 'hostname:  %s:%s\n' "$CF_ACCESS_HOSTNAME" "$CF_ACCESS_PORT"
    printf 'local UDP: 127.0.0.1:%s\n' "$WGTT_LOCAL_UDP"
    if [ -n "$wgtt_pid" ] && pid_alive "$(pid_file wgtt)"; then
        printf 'wg-tcp-tunnel: RUNNING (pid %s)\n' "$wgtt_pid"
    else
        printf 'wg-tcp-tunnel: stopped\n'
    fi
    if [ "$CF_RELAY_MODE" = "cloudflared" ]; then
        if [ -n "$cf_pid" ] && pid_alive "$(pid_file cloudflared)"; then
            printf 'cloudflared:   RUNNING (pid %s)\n' "$cf_pid"
        else
            printf 'cloudflared:   stopped\n'
        fi
    fi
}

# Clean shutdown on SIGTERM/SIGINT: stop children, remove PID files.
cleanup_on_signal() {
    local wgtt_pid cf_pid
    wgtt_pid="$(read_pid "$(pid_file wgtt)")"
    cf_pid="$(read_pid "$(pid_file cloudflared)")"
    [ -n "$wgtt_pid" ] && kill -TERM "$wgtt_pid" 2>/dev/null || true
    [ -n "$cf_pid" ] && kill -TERM "$cf_pid" 2>/dev/null || true
    rm -f "$(pid_file wgtt)" "$(pid_file cloudflared)"
    log "shutting down on signal"
    exit 143
}
trap cleanup_on_signal INT TERM

# --- CLI ----------------------------------------------------------------------------
while [ $# -gt 0 ]; do
    case "$1" in
        --native)      CF_RELAY_MODE="native"; shift ;;
        --cloudflared) CF_RELAY_MODE="cloudflared"; shift ;;
        --peer-config) [ $# -ge 2 ] || { usage; exit 1; }; PEER_CONFIG="$2"; shift 2 ;;
        -h|--help)     usage; exit 0 ;;
        start|stop|status) break ;;
        *) usage; exit 1 ;;
    esac
done

CMD="${1:-}"
if [ -z "$CMD" ]; then
    usage
    exit 1
fi

[ -n "$PEER_CONFIG" ] && parse_peer_config "$PEER_CONFIG"

case "$CMD" in
    start)  cmd_start ;;
    stop)   cmd_stop ;;
    status) select_mode; cmd_status ;;
esac
