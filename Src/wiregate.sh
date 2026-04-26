#!/bin/bash
#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License

# Execute commands through restricted shell for security
secure_exec() {
    ./restricted_shell.sh "$@"
}

# =============================================================================
# Standardized SSL Certificate Retrieval
# =============================================================================
# This function mirrors the Python SSLCertManager priority logic:
# 1. Environment variables (SSL_CERTFILE/SSL_KEYFILE)
# 2. Standard locations (/WireGate/SSL_CERT, ./SSL_CERT, ./configs/ssl, /etc/ssl/wiregate)
#
# Note: SSL is ALWAYS enabled. If no certificates are found here, the Python
# code will auto-generate self-signed certificates.
#
# Usage:
#   if find_ssl_certificates; then
#       echo "Cert: $SSL_CERT_FILE, Key: $SSL_KEY_FILE"
#   else
#       echo "No certificates found (Python will auto-generate)"
#   fi
#
# Sets global variables:
#   SSL_CERT_FILE - Path to certificate file
#   SSL_KEY_FILE  - Path to key file
#   SSL_CERT_DIR  - Directory containing certificates
# =============================================================================
find_ssl_certificates() {
    # Reset global variables
    SSL_CERT_FILE=""
    SSL_KEY_FILE=""
    SSL_CERT_DIR=""
    
    # Priority 1: Check environment variables
    local env_cert="$SSL_CERTFILE"
    local env_key="$SSL_KEYFILE"
    
    if [ -n "$env_cert" ] && [ -n "$env_key" ]; then
        if [ -f "$env_cert" ] && [ -f "$env_key" ] && [ -r "$env_cert" ] && [ -r "$env_key" ]; then
            SSL_CERT_FILE="$env_cert"
            SSL_KEY_FILE="$env_key"
            SSL_CERT_DIR="$(dirname "$env_cert")"
            echo "[SSL] Using certificates from environment variables"
            return 0
        else
            echo "[SSL] Warning: Environment variable certificate paths invalid or unreadable"
        fi
    fi
    
    # Priority 2: Search standard locations (in order)
    local locations=(
        "/WireGate/SSL_CERT"
        "./SSL_CERT"
        "./configs/ssl"
        "/etc/ssl/wiregate"
    )
    
    for location in "${locations[@]}"; do
        local cert_file="$location/cert.pem"
        local key_file="$location/key.pem"
        
        if [ -f "$cert_file" ] && [ -f "$key_file" ] && [ -r "$cert_file" ] && [ -r "$key_file" ]; then
            SSL_CERT_FILE="$cert_file"
            SSL_KEY_FILE="$key_file"
            SSL_CERT_DIR="$location"
            echo "[SSL] Found certificates in: $location"
            return 0
        fi
    done
    
    # No certificates found - Python will auto-generate self-signed certs
    echo "[SSL] No SSL certificates found (self-signed will be auto-generated)"
    return 1
}

# Set up signal handling for the main script
export TOP_PID=$$
trap 'cleanup_and_exit' SIGTERM SIGINT SIGQUIT

# Array to store child process PIDs
declare -a CHILD_PIDS=()

cleanup_and_exit() {
    echo "[WIREGATE] Received stop signal. Cleaning up child processes..."
    echo "[WIREGATE] DEBUG: Cleanup signal received at $(date)"
    
    # Set timeout for graceful shutdown (5 seconds)
    timeout=5
    start_time=$(date +%s)
    
    # Send TERM signal to all child processes
    for pid in "${CHILD_PIDS[@]}"; do
        if kill -0 "$pid" 2>/dev/null; then
            echo "[WIREGATE] Stopping child process $pid"
            secure_exec kill -TERM "$pid" 2>/dev/null || true
        fi
    done
    
    # Wait for graceful shutdown with timeout
    while true; do
        current_time=$(date +%s)
        elapsed=$((current_time - start_time))
        if [ $elapsed -ge $timeout ]; then
            echo "[WIREGATE] Graceful shutdown timeout reached. Force killing processes..."
            break
        fi
        
        # Check if any child processes are still running
        all_stopped=true
        for pid in "${CHILD_PIDS[@]}"; do
            if kill -0 "$pid" 2>/dev/null; then
                all_stopped=false
                break
            fi
        done
        
        if [ "$all_stopped" = true ]; then
            echo "[WIREGATE] All child processes stopped gracefully"
            break
        fi
        
        sleep 0.1
    done
    
    # Force kill any remaining child processes
    for pid in "${CHILD_PIDS[@]}"; do
        if kill -0 "$pid" 2>/dev/null; then
            echo "[WIREGATE] Force killing child process $pid"
            secure_exec kill -KILL "$pid" 2>/dev/null || true
        fi
    done
    
    # Clean up any remaining processes immediately
    # Using kill -0 instead of ps for process checking
    
    echo "[WIREGATE] Cleanup complete. Exiting."
    exit 0
}
heavy_checkmark=$(printf "\xE2\x9C\x94")
heavy_crossmark=$(printf "\xE2\x9C\x97")
PID_FILE=./dashboard.pid
# Authoritative editable configs (wiregate-owned); published copies live under /etc/tor (tor-owned).
TORRC_STAGE_PATH="/WireGate/tor/torrc"
DNS_TORRC_STAGE_PATH="/WireGate/tor/dnstorrc"
TORRC_PATH="/etc/tor/torrc"
DNS_TORRC_PATH="/etc/tor/dnstorrc"
PUBLISH_TOR_CONFIG_SCRIPT="/WireGate/sbin/publish-tor-config.sh"

publish_tor_configs() {
    if [ ! -x "$PUBLISH_TOR_CONFIG_SCRIPT" ]; then
        echo "[TOR] ERROR: publish helper missing or not executable: $PUBLISH_TOR_CONFIG_SCRIPT" >&2
        return 1
    fi
    # The publish helper itself verifies that the auth-config lines
    # (CookieAuthentication 1 + CookieAuthFile <path>) landed in
    # /etc/tor/{torrc,dnstorrc}. If the verify step fails, the helper exits
    # non-zero and we surface that here so the caller can decide whether to
    # abort the Tor bring-up.
    if ! secure_exec "$PUBLISH_TOR_CONFIG_SCRIPT" main; then
        echo "[TOR] ERROR: failed to publish/verify $TORRC_PATH from $TORRC_STAGE_PATH" >&2
        return 1
    fi
    if ! secure_exec "$PUBLISH_TOR_CONFIG_SCRIPT" dns; then
        echo "[TOR] ERROR: failed to publish/verify $DNS_TORRC_PATH from $DNS_TORRC_STAGE_PATH" >&2
        return 1
    fi
}
# Get IPv4 address instead of IPv6
INET_ADDR="$(ip addr show eth0 | grep 'inet ' | awk '{print $2}' | cut -d'/' -f1)"
dashes='------------------------------------------------------------'
equals='============================================================'
log_dir="./log"
export WGD_IPTABLES_DNS=1.1.1.1
WGD_TOR_PROXY="${WGD_TOR_PROXY:-false}"


# Default configuration paths and settings
WGD_CONF_PATH="${WGD_CONF_PATH:-/etc/wireguard}"
WGD_TOR_PLUGIN="${WGD_TOR_PLUGIN:-obfs4}"
WGD_TOR_BRIDGES="${WGD_TOR_BRIDGES:-false}"
# Bash parameter expansion of the form `${VAR:-{US}}` is a footgun: when VAR is
# *unset* bash brace-counts and yields `{US}`, but when VAR is *set* (e.g. to
# `{ch}` from .env) bash terminates the `${...}` at the first `}` and the
# trailing `}` from `}}` becomes literal — so the value silently expands to
# `{ch}}`. Tor is permissive enough to still parse `ExitNodes {ch}}` as Switzerland
# but Tor 0.4.10+ is being tightened, and the corrupted value also leaks into
# the dashboard / API responses where it confuses operators. Use a separate
# variable for the default so the literal `}` never sits inside `${...:-...}`.
__WGD_TOR_EXIT_NODES_DEFAULT='{US}'
WGD_TOR_EXIT_NODES="${WGD_TOR_EXIT_NODES:-$__WGD_TOR_EXIT_NODES_DEFAULT}"
unset __WGD_TOR_EXIT_NODES_DEFAULT
# Defence-in-depth: if a `.env` author re-introduces the typo (e.g. literally
# `WGD_TOR_EXIT_NODES={ch}}`) strip the stray closing brace(s) so the value
# remains a valid CountryCode list. We only touch trailing `}` characters that
# are not balanced by a preceding `{` — `{ch},{de}` stays untouched, `{ch}}`
# becomes `{ch}`.
while :; do
    case "$WGD_TOR_EXIT_NODES" in
        *'}}')
            WGD_TOR_EXIT_NODES="${WGD_TOR_EXIT_NODES%\}}"
            printf '[WIREGATE] Normalised stray trailing `}` in WGD_TOR_EXIT_NODES -> %s\n' "$WGD_TOR_EXIT_NODES" >&2
            ;;
        *) break ;;
    esac
done

__WGD_TOR_DNS_EXIT_NODES_DEFAULT='{US}'
WGD_TOR_DNS_EXIT_NODES="${WGD_TOR_DNS_EXIT_NODES:-$__WGD_TOR_DNS_EXIT_NODES_DEFAULT}"
unset __WGD_TOR_DNS_EXIT_NODES_DEFAULT
while :; do
    case "$WGD_TOR_DNS_EXIT_NODES" in
        *'}}')
            WGD_TOR_DNS_EXIT_NODES="${WGD_TOR_DNS_EXIT_NODES%\}}"
            printf '[WIREGATE] Normalised stray trailing `}` in WGD_TOR_DNS_EXIT_NODES -> %s\n' "$WGD_TOR_DNS_EXIT_NODES" >&2
            ;;
        *) break ;;
    esac
done

# Strip newlines and validate country-code format to prevent torrc injection.
validate_exit_nodes() {
    local varname="$1" value="$2"
    value="$(printf '%s' "$value" | tr -d '\r\n')"
    if [[ "$value" == "default" ]]; then
        printf '%s' "$value"
        return 0
    fi
    if [[ "$value" =~ ^\{[A-Za-z]{2}\}(,\{[A-Za-z]{2}\})*$ ]]; then
        printf '%s' "$value"
        return 0
    fi
    printf '[WIREGATE] WARNING: %s has invalid format (%s), falling back to {US}\n' "$varname" "$value" >&2
    printf '{US}'
}
WGD_TOR_EXIT_NODES="$(validate_exit_nodes WGD_TOR_EXIT_NODES "$WGD_TOR_EXIT_NODES")"
WGD_TOR_DNS_EXIT_NODES="$(validate_exit_nodes WGD_TOR_DNS_EXIT_NODES "$WGD_TOR_DNS_EXIT_NODES")"

if [[ "$AMNEZIA_WG" == "true" ]]; then
    VPN_PROTO_TYPE="AmneziaWG"
else
    VPN_PROTO_TYPE="WireGuard"
fi
svr_config="${WGD_CONF_PATH}/ADMINS.conf"

# Log rotation function - keeps only the N most recent log files
rotate_logs() {
    local keep_count="${WGD_LOG_KEEP_COUNT:-10}"  # Default: keep last 10 files
    local pattern="$1"
    
    if [ -z "$pattern" ] || [ ! -d "$log_dir" ]; then
        return 0
    fi
    
    # Count files matching pattern
    local file_count
    file_count=$(find "$log_dir" -maxdepth 1 -name "$pattern" -type f 2>/dev/null | wc -l | tr -d ' ')
    
    # Only remove if we have more than keep_count
    if [ "$file_count" -gt "$keep_count" ]; then
        local files_to_remove=$((file_count - keep_count))
        echo "[WIREGATE] Rotating logs: keeping $keep_count of $file_count files matching '$pattern'"
        
        # Find all matching files with their modification times
        # Works on both Linux (stat -c%Y) and macOS (stat -f%m)
        # Sort by time (oldest first) and remove the oldest files
        find "$log_dir" -maxdepth 1 -name "$pattern" -type f 2>/dev/null | \
            while IFS= read -r file; do
                # Try Linux stat format first (more common in containers), then macOS format
                local mtime
                mtime=$(stat -c%Y "$file" 2>/dev/null || stat -f%m "$file" 2>/dev/null || echo 0)
                echo "$mtime $file"
            done | \
            sort -n | \
            head -n "$files_to_remove" | \
            while IFS= read -r line; do
                local file="${line#* }"  # Remove timestamp prefix
                if [ -f "$file" ]; then
                    rm -f "$file" 2>/dev/null && echo "[WIREGATE] Removed old log: $(basename "$file")" || true
                fi
            done
    fi
    return 0
}

read_tor_log() {
    local log_file="$1"
    cat "$log_file" 2>/dev/null
}

# Clean up old startup logs
cleanup_old_logs() {
    # Ensure log directory exists
    if [ ! -d "$log_dir" ]; then
        mkdir -p "$log_dir" 2>/dev/null || true
        if [ ! -d "$log_dir" ]; then
            echo "[WIREGATE] Warning: Could not create log directory: $log_dir"
            return 0
        fi
    fi
    
    echo "[WIREGATE] Cleaning up old log files..."
    
    # Rotate each log type
    rotate_logs "tor_startup_log_*.txt"
    rotate_logs "dns_tor_startup_log_*.txt"
    rotate_logs "interface_startup_log_*.txt"
    
    # Clean up tor_circuit_refresh_log.txt if it's too large (keep it but truncate if > 10MB)
    local refresh_log="$log_dir/tor_circuit_refresh_log.txt"
    if [ -f "$refresh_log" ]; then
        local size
        size=$(stat -f%z "$refresh_log" 2>/dev/null || stat -c%s "$refresh_log" 2>/dev/null || echo 0)
        local max_size=10485760  # 10MB in bytes
        if [ "$size" -gt "$max_size" ]; then
            echo "[WIREGATE] Truncating large tor_circuit_refresh_log.txt ($(( size / 1024 / 1024 ))MB > 10MB)"
            tail -n 1000 "$refresh_log" > "$refresh_log.tmp" && mv "$refresh_log.tmp" "$refresh_log" 2>/dev/null || true
        fi
    fi
    
    echo "[WIREGATE] Log cleanup complete"
}

help() {
    echo "Usage: ./wiregate.sh [command]"
    echo "Commands:"
    echo "  install"
    echo "  start"
    echo "  stop"
}

get_obfs4_bridges() {
    printf "[TOR] Fetching obfs4 bridges from Tor's BridgeDB...\n"
    
    # Use torflux Go program to fetch bridges
    if [ ! -f "./torflux" ]; then
        echo "[TOR-DEBUG] ERROR: ./torflux not found"
        echo "[TOR] No obfs4 bridges found or request failed."
        export bridges=""
        return 1
    fi
    
    local fetched_bridges=$(secure_exec ./torflux --get-bridges=obfs4 2>&1)
    torflux_exit_code=$?
    
    if [ $torflux_exit_code -ne 0 ]; then
        printf "[TOR-DEBUG] torflux error output: $fetched_bridges\n"
        echo "[TOR] No obfs4 bridges found or request failed."
        export bridges=""
        return 1
    fi
    
    bridges_count=$(printf '%s\n' "$fetched_bridges" | grep -c "obfs4" 2>/dev/null)
    bridges_count=${bridges_count:-0}
    printf "[TOR-DEBUG] Extracted bridges count: $bridges_count\n"
    
    if [ "$bridges_count" -gt 0 ]; then
        printf "[TOR] Bridges fetched successfully!\n"
        echo "$fetched_bridges" | while read -r bridge; do
            if [ -n "$bridge" ]; then
                echo "[TOR-BRIDGE] $bridge"
            fi
        done
        export bridges="$fetched_bridges"
    else
        echo "[TOR] No obfs4 bridges found or request failed."
        export bridges=""
    fi
}
get_webtunnel_bridges() {
    printf "[TOR] Fetching WebTunnel bridges from Tor's BridgeDB...\n"

    # Use torflux Go program to fetch bridges
    if [ ! -f "./torflux" ]; then
        echo "[TOR-DEBUG] ERROR: ./torflux not found"
        echo "[TOR] No WebTunnel bridges found or request failed."
        export bridges=""
        return 1
    fi
    
    local fetched_bridges=$(secure_exec ./torflux --get-bridges=webtunnel 2>&1)
    torflux_exit_code=$?
    
    if [ $torflux_exit_code -ne 0 ]; then
        printf "[TOR-DEBUG] torflux error output: $fetched_bridges\n"
        echo "[TOR] No WebTunnel bridges found or request failed."
        export bridges=""
        return 1
    fi
    
    bridges_count=$(printf '%s\n' "$fetched_bridges" | grep -c "webtunnel" 2>/dev/null)
    bridges_count=${bridges_count:-0}
    printf "[TOR-DEBUG] Extracted bridges count: $bridges_count\n"
    
    if [ "$bridges_count" -gt 0 ]; then
        printf "[TOR] Bridges fetched successfully!\n"
        echo "$fetched_bridges" | while read -r bridge; do
            if [ -n "$bridge" ]; then
                echo "[TOR-BRIDGE] $bridge"
            fi
        done
        export bridges="$fetched_bridges"
    else
        echo "[TOR] No WebTunnel bridges found or request failed."
        export bridges=""
    fi
}
make_torrc() {
    printf "%s\n" "$dashes"
    printf "[TOR] Generating torrc to $TORRC_STAGE_PATH...\n"
    if [ -f "$TORRC_STAGE_PATH" ]; then
    secure_exec rm "$TORRC_STAGE_PATH" 
    fi

    if [[ "$WGD_TOR_PLUGIN" == "webtunnel" ]]; then
    get_webtunnel_bridges
    elif [[ "$WGD_TOR_PLUGIN" == "obfs4" ]]; then
    get_obfs4_bridges
    fi
    
    if [[ "$WGD_TOR_BRIDGES" == "true" ]]; then
    echo -e "UseBridges 1\n" >> "$TORRC_STAGE_PATH"
    printf "[TOR] Adding bridges to $TORRC_STAGE_PATH...\n"
    printf "[TOR] Bridges added to $TORRC_STAGE_PATH successfully!\n"
    fi

    echo -e "AutomapHostsOnResolve 1 \n" >> "$TORRC_STAGE_PATH"
    echo -e "VirtualAddrNetwork 10.192.0.0/10 \n" >> "$TORRC_STAGE_PATH"
    echo -e "MaxMemInQueues 128 MB \n" >> "$TORRC_STAGE_PATH"

    echo -e "ControlPort 9051 \n" >> "$TORRC_STAGE_PATH"
    # All Tor control-port consumers (vanguards, torflux, healthcheck) run as
    # the `tor` user and authenticate via the cookie file. There is no
    # HashedControlPassword line and no cleartext password anywhere in env or
    # argv. The cookie path is also reported by Tor over PROTOCOLINFO, so
    # clients don't need to know it ahead of time.
    #
    # `CookieAuthFileGroupReadable 1` makes the 0640 cookie file readable by
    # members of the `tor` group. The wiregate user is added to that group at
    # image build time, which lets `./healthcheck --tor` (invoked unprivileged
    # by Docker HEALTHCHECK and the dashboard /health endpoint) authenticate
    # without sudo while keeping the cookie unreadable to other accounts.
    echo -e "CookieAuthentication 1\n" >> "$TORRC_STAGE_PATH"
    echo -e "CookieAuthFile /var/lib/tor/control_auth_cookie\n" >> "$TORRC_STAGE_PATH"
    echo -e "CookieAuthFileGroupReadable 1\n" >> "$TORRC_STAGE_PATH"
    # Without DataDirectoryGroupReadable Tor chmods DataDirectory to 0700,
    # which blocks the wiregate user (in group tor) from traversing into
    # /var/lib/tor to reach the cookie file even though the file itself is
    # 0640. Setting this to 1 chmods the dir to 0750 so group `tor` can `cd`.
    echo -e "DataDirectoryGroupReadable 1\n" >> "$TORRC_STAGE_PATH"
    # Only add User directive when running as root (not when using sudo -u tor)
    # When running as non-root with sudo -u tor, Tor is already the tor user
    if test -w /root 2>/dev/null; then
        echo -e "User tor \n" >> "$TORRC_STAGE_PATH"
    fi
    echo -e "Log notice file /var/log/tor/log \n" >> "$TORRC_STAGE_PATH"
    echo -e "DataDirectory /var/lib/tor \n" >> "$TORRC_STAGE_PATH"
    echo -e "TransPort ${INET_ADDR}:59040 IsolateClientAddr IsolateClientProtocol IsolateDestAddr IsolateDestPort \n" >> "$TORRC_STAGE_PATH"

    echo -e "ClientTransportPlugin ${WGD_TOR_PLUGIN} exec /usr/local/bin/${WGD_TOR_PLUGIN} \n" >> "$TORRC_STAGE_PATH"
    
    if [[ "$WGD_TOR_EXIT_NODES" == "default" ]]; then
    echo "Using Default"
    elif [[ -n "$WGD_TOR_EXIT_NODES" ]]; then
    echo -e "ExitNodes $WGD_TOR_EXIT_NODES \n" >> "$TORRC_STAGE_PATH"
    else
    echo "Invalid input. Please use the correct format: {US},{GB},{AU}, etc."
    fi

    if [[ "$WGD_TOR_PLUGIN" == "snowflake" ]]; then
    echo -e "Bridge snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478,stun:stun.bluesip.net:3478,stun:stun.dus.net:3478,stun:stun.epygi.com:3478,stun:stun.sonetel.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.voys.nl:3478 utls-imitate=hellorandomizedalpn \n" >> "$TORRC_STAGE_PATH"
    echo -e "Bridge snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478,stun:stun.bluesip.net:3478,stun:stun.dus.net:3478,stun:stun.epygi.com:3478,stun:stun.sonetel.net:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.voys.nl:3478 utls-imitate=hellorandomizedalpn \n" >> "$TORRC_STAGE_PATH"
  
    else
    echo "$bridges" | while read -r bridge; do
        echo "Bridge $bridge" >> "$TORRC_STAGE_PATH"
    done
    fi
    printf "%s\n" "$dashes"
}
make_dns_torrc() {
    printf "%s\n" "$dashes"
    printf "[TOR-DNS] Generating DNS-torrc to $DNS_TORRC_STAGE_PATH...\n"
    if [ -f "$DNS_TORRC_STAGE_PATH" ]; then
    secure_exec rm "$DNS_TORRC_STAGE_PATH" 
    fi

    if [[ "$WGD_TOR_PLUGIN" == "webtunnel" ]]; then
    get_webtunnel_bridges
    elif [[ "$WGD_TOR_PLUGIN" == "obfs4" ]]; then
    get_obfs4_bridges
    fi

    if [[ "$WGD_TOR_BRIDGES" == "true" ]]; then
    echo -e "UseBridges 1\n" >> "$DNS_TORRC_STAGE_PATH"
    printf "[TOR-DNS] Adding bridges to $DNS_TORRC_STAGE_PATH...\n"
    printf "[TOR-DNS] Bridges added to $DNS_TORRC_STAGE_PATH successfully!\n"
    fi

    echo -e "AutomapHostsOnResolve 1 \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "VirtualAddrNetwork 10.193.0.0/10 \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "MaxMemInQueues 128 MB \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "ControlPort 9054 \n" >> "$DNS_TORRC_STAGE_PATH"
    # See make_torrc for the rationale: cookie auth only, no password.
    # GroupReadable lets the wiregate user (member of group `tor`) read the
    # cookie so unprivileged healthcheck invocations succeed.
    echo -e "CookieAuthentication 1\n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "CookieAuthFile /var/lib/tor/dns/control_auth_cookie\n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "CookieAuthFileGroupReadable 1\n" >> "$DNS_TORRC_STAGE_PATH"
    # See make_torrc: required so group `tor` can traverse into the data dir
    # to reach the cookie file.
    echo -e "DataDirectoryGroupReadable 1\n" >> "$DNS_TORRC_STAGE_PATH"
    # Only add User directive when running as root (not when using sudo -u tor)
    # When running as non-root with sudo -u tor, Tor is already the tor user
    if test -w /root 2>/dev/null; then
        echo -e "User tor \n" >> "$DNS_TORRC_STAGE_PATH"
    fi
    echo -e "Log notice file /var/log/tor/dnslog \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "DataDirectory /var/lib/tor/dns \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "ClientTransportPlugin ${WGD_TOR_PLUGIN} exec /usr/local/bin/${WGD_TOR_PLUGIN} \n" >> "$DNS_TORRC_STAGE_PATH"
    if [[ "$WGD_TOR_DNS_EXIT_NODES" == "default" ]]; then
    echo "Using Default"
    elif [[ -n "$WGD_TOR_DNS_EXIT_NODES" ]]; then
    echo -e "ExitNodes $WGD_TOR_DNS_EXIT_NODES \n" >> "$DNS_TORRC_STAGE_PATH"
    else
    echo "Invalid input. Please use the correct format: {US},{GB},{AU}, etc."
    fi

    echo -e "SocksPort ${INET_ADDR}:9053 \n" >> "$DNS_TORRC_STAGE_PATH"

    if [[ "$WGD_TOR_PLUGIN" == "snowflake" ]]; then
    echo -e "Bridge snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478,stun:stun.bluesip.net:3478,stun:stun.dus.net:3478,stun:stun.epygi.com:3478,stun:stun.sonetel.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.voys.nl:3478 utls-imitate=hellorandomizedalpn \n" >> "$DNS_TORRC_STAGE_PATH"
    echo -e "Bridge snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478,stun:stun.bluesip.net:3478,stun:stun.dus.net:3478,stun:stun.epygi.com:3478,stun:stun.sonetel.net:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.voys.nl:3478 utls-imitate=hellorandomizedalpn \n" >> "$DNS_TORRC_STAGE_PATH"
  

    
    else
    echo "$bridges" | while read -r bridge; do
        echo "Bridge $bridge" >> "$DNS_TORRC_STAGE_PATH"
    done
    fi

    printf "%s\n" "$dashes"
}
# _run_oneshot_vanguards: launch a one-shot vanguards run as the tor user.
# Authenticates to Tor's control port via CookieAuthentication (configured in
# make_torrc / make_dns_torrc); no cleartext password is passed on argv.
# Sudoers grants `wiregate ALL=(tor) NOPASSWD: /WireGate/vanguards`.
_run_oneshot_vanguards() {
    local vg_port=$1
    local vg_state=$2
    sudo -u tor /WireGate/vanguards --one_shot_vanguards --state "${vg_state}" \
        --control_port "${vg_port}" &
}
run_tor_flux() {
    # Start both Tor processes as tor user (required for non-root operation)
    # Use sudo -u tor to run Tor as the tor user when running as non-root
    # Check if we're root by testing write access to /root (works in minimal environments)
    if test -w /root 2>/dev/null; then
        # Running as root, use direct tor command
        TOR_CMD="tor"
    else
        # Running as non-root, use sudo to run as tor user
        TOR_CMD="sudo -u tor tor"
    fi
    
    # Ensure Tor directories exist and have correct permissions before starting
    # Use sudo for creating system directories that require elevated privileges
    sudo mkdir -p /var/lib/tor /var/log/tor /var/lib/tor/vanguards 2>/dev/null || true
    sudo chown -R tor:tor /var/lib/tor/ /var/log/tor/ 2>/dev/null || true
    # Set /var/lib/tor to 750 (readable by tor group members like wiregate, but only tor user can write)
    sudo chmod 750 /var/lib/tor/ 2>/dev/null || true
    # Ensure vanguards subdirectory is writable by tor user
    sudo chown -R tor:tor /var/lib/tor/vanguards 2>/dev/null || true
    sudo chmod 700 /var/lib/tor/vanguards 2>/dev/null || true
    # Set /var/log/tor to 755 (readable by wiregate user to check for log files, but files owned by tor)
    sudo chmod 755 /var/log/tor/ 2>/dev/null || true
    
    # Start Tor processes and capture both stdout and stderr to see any errors
    local startup_log1="$log_dir/tor_startup_log_$(date +'%Y-%m-%d_%H-%M-%S').txt"
    local startup_log2="$log_dir/dns_tor_startup_log_$(date +'%Y-%m-%d_%H-%M-%S').txt"
    
    echo "[TOR] Starting main Tor instance with command: $TOR_CMD -f /etc/tor/torrc"
    { date; echo "Command: $TOR_CMD -f /etc/tor/torrc"; $TOR_CMD -f /etc/tor/torrc 2>&1; printf "\n\nExit code: $?\n\n"; } >> "$startup_log1" 2>&1 &
    local tor_pid1=$!
    
    echo "[TOR] Starting DNS Tor instance with command: $TOR_CMD -f /etc/tor/dnstorrc"
    { date; echo "Command: $TOR_CMD -f /etc/tor/dnstorrc"; $TOR_CMD -f /etc/tor/dnstorrc 2>&1; printf "\n\nExit code: $?\n\n"; } >> "$startup_log2" 2>&1 &
    local tor_pid2=$!
    
    # Store Tor PIDs for cleanup
    echo "$tor_pid1" > "$log_dir/tor_pid1.txt" 2>/dev/null || true
    echo "$tor_pid2" > "$log_dir/tor_pid2.txt" 2>/dev/null || true
    
    # Wait a moment and check if processes are still running
    sleep 2
    if ! kill -0 "$tor_pid1" 2>/dev/null; then
        echo "[TOR] ERROR: Main Tor process (PID $tor_pid1) died immediately. Check $startup_log1 for errors."
        tail -20 "$startup_log1" 2>/dev/null || echo "Could not read startup log"
    fi
    if ! kill -0 "$tor_pid2" 2>/dev/null; then
        echo "[TOR] ERROR: DNS Tor process (PID $tor_pid2) died immediately. Check $startup_log2 for errors."
        tail -20 "$startup_log2" 2>/dev/null || echo "Could not read startup log"
    fi

    start_time=$(date +%s)
    retries=0
    max_retries=142  # 5 minutes with 3s intervals

    # Wait for log files to be created
    while [ ! -f "/var/log/tor/log" ] || [ ! -f "/var/log/tor/dnslog" ]; do
        sleep 1
        retries=$((retries + 1))
        if [ $retries -ge 30 ]; then # Wait up to 30 seconds for log files
            echo "[TOR] Error: One or both log files were not created after 30 seconds"
            echo "[TOR] Checking if Tor processes are running..."
            if kill -0 "$tor_pid1" 2>/dev/null; then
                echo "[TOR] Main Tor process (PID $tor_pid1) is still running"
            else
                echo "[TOR] Main Tor process (PID $tor_pid1) is NOT running. Last 20 lines of log:"
                tail -20 "$startup_log1" 2>/dev/null || echo "Could not read log"
            fi
            if kill -0 "$tor_pid2" 2>/dev/null; then
                echo "[TOR] DNS Tor process (PID $tor_pid2) is still running"
            else
                echo "[TOR] DNS Tor process (PID $tor_pid2) is NOT running. Last 20 lines of log:"
                tail -20 "$startup_log2" 2>/dev/null || echo "Could not read log"
            fi
            return 1
        fi
    done

    retries=0 # Reset retries for bootstrap check
    main_bootstrapped=false
    dns_bootstrapped=false
    
    # Wait for both Tor instances to be fully booted
    while ([ "$main_bootstrapped" != "true" ] || [ "$dns_bootstrapped" != "true" ]) && [ $retries -lt $max_retries ]; do
        sleep 3
        retries=$((retries + 1))
        
        # Check main Tor bootstrap status
        if [ "$main_bootstrapped" != "true" ] && read_tor_log "/var/log/tor/log" | grep -q 'Bootstrapped 100%'; then
            main_bootstrapped=true
            echo "[TOR] Main Tor instance bootstrapped 100%"
        fi
        
        # Check DNS Tor bootstrap status
        if [ "$dns_bootstrapped" != "true" ] && read_tor_log "/var/log/tor/dnslog" | grep -q 'Bootstrapped 100%'; then
            dns_bootstrapped=true
            echo "[TOR] DNS Tor instance bootstrapped 100%"
        fi
        
        elapsed_time=$(( $(date +%s) - start_time ))
        if [ $elapsed_time -ge 300 ]; then
            echo "[TOR] Bootstrap timeout. Restarting Tor processes..."
            secure_exec pkill tor >/dev/null 2>&1
            sleep 0.5

            # Restart Tor processes and capture their PIDs
            # Use same TOR_CMD variable set at function start
            local restart_log1="$log_dir/tor_startup_log_$(date +'%Y-%m-%d_%H-%M-%S').txt"
            local restart_log2="$log_dir/dns_tor_startup_log_$(date +'%Y-%m-%d_%H-%M-%S').txt"
            { date; echo "Command: $TOR_CMD -f /etc/tor/torrc"; $TOR_CMD -f /etc/tor/torrc 2>&1; printf "\n\nExit code: $?\n\n"; } >> "$restart_log1" 2>&1 &
            tor_pid1=$!
            { date; echo "Command: $TOR_CMD -f /etc/tor/dnstorrc"; $TOR_CMD -f /etc/tor/dnstorrc 2>&1; printf "\n\nExit code: $?\n\n"; } >> "$restart_log2" 2>&1 &
            tor_pid2=$!
            
            # Update stored PIDs
            echo "$tor_pid1" > "$log_dir/tor_pid1.txt" 2>/dev/null || true
            echo "$tor_pid2" > "$log_dir/tor_pid2.txt" 2>/dev/null || true

            start_time=$(date +%s)
            retries=0
            main_bootstrapped=false
            dns_bootstrapped=false
        fi
    done

    if [ $retries -ge $max_retries ]; then
        echo "[TOR] Exiting: Bootstrap unsuccessful for one or both Tor instances."
        return
    fi

    echo "[TOR] Both Tor instances bootstrapped successfully!"

    # Main loop for periodic circuit renewal
    while true; do
        # Use cryptographically secure random for sleep time
        sleep_time=$(secure_exec od -An -N2 -tu2 /dev/urandom | secure_exec tr -d ' ')
        sleep_time=$(( (sleep_time % 600) + 142 ))
        printf "%s\n" "$dashes"
        printf "%s\n" "$dashes"
        sleep "$sleep_time"
        printf "%s\n" "$dashes"
        echo "[TOR] Sending Signal for New Circuits..."
        ./torflux &
        local torflux_pid=$!
        CHILD_PIDS+=("$torflux_pid")
        printf "%s\n" "$dashes"
        echo "[TOR] New circuit in $sleep_time seconds..."
    done
}
generate_awgd_values() {
        # Cryptographically secure random generator for a range
        secure_rand_range() {
            local min=$1
            local max=$2
            local range=$((max - min + 1))
            local bytes_needed=4  # Use 4 bytes for good entropy
            local random_bytes=$(od -An -N$bytes_needed -tu4 /dev/urandom | tr -d ' ')
            local random_value=$((random_bytes % range))
            echo $((min + random_value))
        }

        # Generate WGD_JC (1 ≤ Jc ≤ 128; recommended 3 to 10)
        export WGD_JC=$(secure_rand_range 3 10)

            # Generate WGD_JMIN and WGD_JMAX (Jmin < Jmax; Jmax ≤ 1280; recommended Jmin=50, Jmax=1000)
            export WGD_JMIN=$(secure_rand_range 50 500)
            export WGD_JMAX=$(secure_rand_range $((WGD_JMIN + 1)) 1000)

        # Generate WGD_S1 and WGD_S2 (S1 < 1280, S2 < 1280; S1 + 56 ≠ S2; recommended 15 ≤ S1, S2 ≤ 150)
        while :; do
            S1=$(secure_rand_range 15 150)
            S2=$(secure_rand_range 15 150)
            [ $((S1 + 56)) -ne $S2 ] && break
        done
        export WGD_S1=$S1
        export WGD_S2=$S2

        # Generate unique H1, H2, H3, and H4 (5 ≤ H ≤ 2147483647)
        declare -A unique_hashes
        for h in H1 H2 H3 H4; do
            while :; do
            val=$(secure_rand_range 5 2147483647)
            if [[ -z ${unique_hashes[$val]} ]]; then
                unique_hashes[$val]=1
                export "WGD_$h=$val"
                break
            fi
            done
        done
        
        # Generate CPS packets if not manually provided
        if [[ -z "$WGD_I1" ]]; then
            generate_cps_packets_from_library
        fi
        
        # Debug: Verify I parameters were generated
        if [[ "$AMNEZIA_WG" == "true" ]]; then
            echo "[WIREGATE] AmneziaWG I parameter status:"
            [[ -n "$WGD_I1" ]] && echo "[WIREGATE]   WGD_I1 = $WGD_I1" || echo "[WIREGATE]   WGD_I1 = (not set)"
            [[ -n "$WGD_I2" ]] && echo "[WIREGATE]   WGD_I2 = $WGD_I2" || echo "[WIREGATE]   WGD_I2 = (not set)"
            [[ -n "$WGD_I3" ]] && echo "[WIREGATE]   WGD_I3 = $WGD_I3" || echo "[WIREGATE]   WGD_I3 = (not set)"
            [[ -n "$WGD_I4" ]] && echo "[WIREGATE]   WGD_I4 = $WGD_I4" || echo "[WIREGATE]   WGD_I4 = (not set)"
            [[ -n "$WGD_I5" ]] && echo "[WIREGATE]   WGD_I5 = $WGD_I5" || echo "[WIREGATE]   WGD_I5 = (not set)"
        fi
}

# Generate CPS (Custom Protocol Signature) packets from JSON library
generate_cps_packets_from_library() {
    local patterns_file="/WireGate/configs/cps_patterns/patterns.json"
    local protocol_map="I1:quic I2:http_get I3:dns I4:json I5:http_response"
    
    # Check if patterns file exists
    if [[ ! -f "$patterns_file" ]]; then
        echo "[WIREGATE] CPS pattern library not found at $patterns_file, skipping CPS generation"
        echo "[WIREGATE] I1-I5 parameters will not be added to configs"
        return
    fi
    
    # Cryptographically secure random integer in range
    secure_rand_range() {
        local min=$1
        local max=$2
        local range=$((max - min + 1))
        local bytes_needed=4
        local random_bytes=$(od -An -N$bytes_needed -tu4 /dev/urandom | tr -d ' ')
        local random_value=$((random_bytes % range))
        echo $((min + random_value))
    }
    
    
    # Check if we have jq or can parse JSON with awk/sed
    if command -v jq >/dev/null 2>&1; then
        # Use jq to extract patterns
        for mapping in $protocol_map; do
            local var_name="${mapping%%:*}"
            local protocol="${mapping##*:}"
            
            # Get all patterns for this protocol
            local patterns=$(jq -r ".patterns[] | select(.protocol == \"$protocol\") | .cps_pattern" "$patterns_file" 2>/dev/null)
            
            if [[ -n "$patterns" ]]; then
                # Count patterns and pick a random one
                local pattern_count=$(echo "$patterns" | grep -c "^" || echo "0")
                if [[ "$pattern_count" -gt 0 ]]; then
                    local random_line=$(od -An -N2 -tu2 /dev/urandom | tr -d ' ')
                    local line_num=$(( (random_line % pattern_count) + 1 ))
                    local selected_pattern=$(echo "$patterns" | sed -n "${line_num}p")
                    
                    if [[ -n "$selected_pattern" ]]; then
                        # Use the pattern directly from library without randomization
                        export "WGD_${var_name}=$selected_pattern"
                        echo "[WIREGATE] Loaded CPS pattern for $var_name from library (protocol: $protocol)"
                    fi
                fi
            fi
        done
    else
        # Fallback: parse JSON with awk/sed (more fragile but works without jq)
        for mapping in $protocol_map; do
            local var_name="${mapping%%:*}"
            local protocol="${mapping##*:}"
            
            # Extract patterns using awk/sed
            local patterns=$(awk -v protocol="$protocol" '
                BEGIN { in_pattern = 0; current_protocol = ""; pattern = ""; }
                /"protocol"/ { 
                    match($0, /"protocol"\s*:\s*"([^"]+)"/, arr); 
                    current_protocol = arr[1]; 
                }
                /"cps_pattern"/ { 
                    if (current_protocol == protocol) {
                        match($0, /"cps_pattern"\s*:\s*"([^"]+)"/, arr); 
                        if (arr[1] != "") print arr[1];
                    }
                }
            ' "$patterns_file" 2>/dev/null)
            
            if [[ -n "$patterns" ]]; then
                local pattern_count=$(echo "$patterns" | grep -c "^" || echo "0")
                if [[ "$pattern_count" -gt 0 ]]; then
                    local random_line=$(od -An -N2 -tu2 /dev/urandom | tr -d ' ')
                    local line_num=$(( (random_line % pattern_count) + 1 ))
                    local selected_pattern=$(echo "$patterns" | sed -n "${line_num}p")
                    
                    if [[ -n "$selected_pattern" ]]; then
                        # Use the pattern directly from library without randomization
                        export "WGD_${var_name}=$selected_pattern"
                        echo "[WIREGATE] Loaded CPS pattern for $var_name from library (protocol: $protocol)"
                    fi
                fi
            fi
        done
    fi
}

_checkWireguard(){
	if ! secure_exec wg -h > /dev/null 2>&1
	then
		printf "[WIREGATE] %s ${VPN_PROTO_TYPE} is not installed. Please follow instruction on https://www.wireguard.com/install/ to install. \n" "$heavy_crossmark"
		kill  $TOP_PID
	fi
	if ! secure_exec wg-quick -h > /dev/null 2>&1
	then
		printf "[WIREGATE] %s ${VPN_PROTO_TYPE} is not installed. Please follow instruction on https://www.wireguard.com/install/ to install. \n" "$heavy_crossmark"
		kill  $TOP_PID
	fi
}
check_dashboard_status(){
  # Use netstat to find listening ports (works in Docker containers that don't have ps)
  # Check for WireGate Dashboard on port 6060
  if netstat -tulpn 2>/dev/null | grep -q ":6060 "; then
      return 0
  fi
  
  return 1
}

dashboard_start() {
    printf "%s\n" "$equals"
    
    # SSL is ALWAYS enabled. The Python code will:
    # 1. Use custom certs from SSL_CERTFILE/SSL_KEYFILE env vars (if set)
    # 2. Search standard locations for certs
    # 3. Auto-generate self-signed certs if none found
    
    echo "[WIREGATE] Starting dashboard with SSL (always enabled)..."
    
    # Check for existing certificates (informational only)
    if find_ssl_certificates; then
        echo "[WIREGATE] Using existing SSL certificates from: $SSL_CERT_DIR"
        # Pass explicit paths if found (highest priority)
        ./wiregate --certfile "$SSL_CERT_FILE" --keyfile "$SSL_KEY_FILE" &
    else
        echo "[WIREGATE] No certificates found - self-signed will be auto-generated"
        echo "[WIREGATE] To use custom certificates, set SSL_CERTFILE/SSL_KEYFILE or place"
        echo "[WIREGATE] cert.pem and key.pem in: /WireGate/SSL_CERT/, ./configs/ssl/, etc."
        ./wiregate &
    fi
    
    local wiregate_pid=$!
    echo "$wiregate_pid" > "$PID_FILE"
    CHILD_PIDS+=("$wiregate_pid")
    echo "[WIREGATE] Started HTTPS server (PID: $wiregate_pid)"
    echo "[WIREGATE] Access via: https://your-domain:6060"
}
dashboard_stop () {
    printf "%s\n" "$equals"  
    echo "[WIREGATE] Stopping WireGuard Dashboard and Tor."

    # Set timeout for graceful shutdown (3 seconds)
    timeout=3
    start_time=$(date +%s)

    # Stop main process
    if test -f "$PID_FILE"; then
        local pid=$(cat "$PID_FILE")
        if kill -0 "$pid" 2>/dev/null; then
            echo "[WIREGATE] Stopping main process (PID: $pid)"
            sudo kill -TERM "$pid" 2>/dev/null || true
            
            # Wait for graceful shutdown with timeout
            while kill -0 "$pid" 2>/dev/null; do
                current_time=$(date +%s)
                elapsed=$((current_time - start_time))
                if [ $elapsed -ge $timeout ]; then
                    echo "[WIREGATE] Force killing main process"
                    sudo kill -KILL "$pid" 2>/dev/null || true
                    break
                fi
                sleep 0.1
            done
        fi
        secure_exec rm -f "$PID_FILE"
    else
        echo "[WIREGATE] No PID file found. Looking for running processes..."
    fi
    
    # Kill all remaining processes immediately
    # Using kill -0 instead of ps for process checking
    # The main process should handle most cleanup through the PID file
    
    printf "[WIREGATE] All processes stopped.\n"
    printf "%s\n" "$equals"
    exit 0
}
stop_wiregate() {
    if test -f "$PID_FILE"; then
        dashboard_stop
    else
        # Try to find wiregate process by checking /proc filesystem
        # or by using the PID file if available
        echo "[WIREGATE] No PID file found. Attempting to stop processes..."
        
        # Check if wiregate process is running by testing if we can send signal to known PIDs
        # Since we track CHILD_PIDS in the main script, try those first
        found_pids=""
        if [ -n "${CHILD_PIDS:-}" ] && [ ${#CHILD_PIDS[@]} -gt 0 ]; then
            for pid in "${CHILD_PIDS[@]}"; do
                if kill -0 "$pid" 2>/dev/null; then
                    found_pids="$found_pids $pid"
                fi
            done
        fi
        
        # Also check common locations where wiregate might be running
        # Try reading from /proc to find processes (alternative to ps)
        for pid_dir in /proc/*/; do
            pid=$(basename "$pid_dir" 2>/dev/null)
            # Check if it's a numeric PID
            case "$pid" in
                ''|*[!0-9]*) continue ;;
            esac
            
            # Check if this process is wiregate by reading cmdline
            if [ -r "$pid_dir/cmdline" ] 2>/dev/null; then
                cmdline=$(cat "$pid_dir/cmdline" 2>/dev/null | tr '\0' ' ')
                if echo "$cmdline" | grep -q "[.]\/wiregate\|wiregate$"; then
                    found_pids="$found_pids $pid"
                fi
            fi
        done
        
        if [ -z "$found_pids" ]; then
            echo "[WIREGATE] No running wiregate processes found."
        else
            echo "[WIREGATE] Found running wiregate processes:$found_pids"
            # Set timeout for graceful shutdown (2 seconds)
            timeout=2
            start_time=$(date +%s)
            
            # Send TERM signal to all processes (replace xargs with loop)
            for pid in $found_pids; do
                sudo kill -TERM "$pid" 2>/dev/null || true
            done
            
            # Wait for graceful shutdown with timeout
            while true; do
                current_time=$(date +%s)
                elapsed=$((current_time - start_time))
                if [ $elapsed -ge $timeout ]; then
                    echo "[WIREGATE] Force killing remaining processes"
                    for pid in $found_pids; do
                        if kill -0 "$pid" 2>/dev/null; then
                            sudo kill -KILL "$pid" 2>/dev/null || true
                        fi
                    done
                    break
                fi
                
                # Check if any processes are still running
                all_stopped=true
                for pid in $found_pids; do
                    if kill -0 "$pid" 2>/dev/null; then
                        all_stopped=false
                        break
                    fi
                done
                
                if [ "$all_stopped" = true ]; then
                    echo "[WIREGATE] All processes stopped gracefully"
                    break
                fi
                
                sleep 0.1
            done
        fi
        
        # Clean up any remaining processes immediately
        # Using kill -0 instead of ps for process checking
        # The main process should handle most cleanup through the PID file
    fi
}
init_tor_vanguards() {
    printf "%s\n" "$equals"
    printf "[TOR] Starting Tor & VanGuards ...\n"
    printf "%s\n" "$equals"
    
    # Wait for both Tor log files to be created
    retries=0
    max_file_wait=60  # Wait up to 60 seconds for log files to appear
    
    while ([[ ! -f "/var/log/tor/log" ]] || [[ ! -f "/var/log/tor/dnslog" ]]) && [ $retries -lt $max_file_wait ]; do
        echo "[TOR-VANGUARDS] Waiting for Tor log files to be created... ($retries/$max_file_wait)"
        sleep 1
        retries=$((retries + 1))
    done
    
    if [[ ! -f "/var/log/tor/log" ]] || [[ ! -f "/var/log/tor/dnslog" ]]; then
        echo "[TOR-VANGUARDS] One or both Tor log files not found after waiting. Skipping vanguards.py start."
        return
    fi

    # Wait for both Tor instances to be fully booted
    retries=0
    max_retries=300  # Max wait time is 15 minutes (300 retries * 3 seconds)
    main_bootstrapped_percent=0
    dns_bootstrapped_percent=0
    previous_main_percent=-1
    previous_dns_percent=-1

    while ([ $main_bootstrapped_percent -lt 100 ] || [ $dns_bootstrapped_percent -lt 100 ]) && [ $retries -lt $max_retries ]; do
        # Extract the latest bootstrapped percentage from both log files
        main_bootstrapped_percent=$(read_tor_log "/var/log/tor/log" | grep -o 'Bootstrapped [0-9]\{1,3\}%' | tail -n 1 | grep -o '[0-9]\{1,3\}')
        main_bootstrapped_percent=${main_bootstrapped_percent:-0}  # Default to 0 if not found
        
        dns_bootstrapped_percent=$(read_tor_log "/var/log/tor/dnslog" | grep -o 'Bootstrapped [0-9]\{1,3\}%' | tail -n 1 | grep -o '[0-9]\{1,3\}')
        dns_bootstrapped_percent=${dns_bootstrapped_percent:-0}  # Default to 0 if not found

        # Update the loading bars only if the percentages have changed
        if [ "$main_bootstrapped_percent" -ne "$previous_main_percent" ] || [ "$dns_bootstrapped_percent" -ne "$previous_dns_percent" ]; then
            previous_main_percent=$main_bootstrapped_percent
            previous_dns_percent=$dns_bootstrapped_percent

            # Generate loading bars
            bar_length=25  # Adjusted bar length to fit better on screen
            
            # Main Tor loading bar
            main_filled_length=$(( (main_bootstrapped_percent * bar_length + 99) / 100 ))
            main_empty_length=$((bar_length - main_filled_length))
            
            # DNS Tor loading bar
            dns_filled_length=$(( (dns_bootstrapped_percent * bar_length + 99) / 100 ))
            dns_empty_length=$((bar_length - dns_filled_length))

            # Display the loading bars with updated progress
            printf "%s\n" "$dashes"
            printf "[TOR-VANGUARDS] Main Tor: ["
            # Create filled bar using while loop
            i=1
            while [ $i -le $main_filled_length ]; do
                printf "#"
                i=$((i + 1))
            done
            
            # Only print "-" if not fully bootstrapped
            if [ "$main_bootstrapped_percent" -lt 100 ]; then
                # Create empty bar using while loop
                i=1
                while [ $i -le $main_empty_length ]; do
                    printf "-"
                    i=$((i + 1))
                done
            fi
            
            printf "] %s%%\n" "$main_bootstrapped_percent"
            
            printf "[TOR-VANGUARDS] DNS Tor: ["
            # Create filled bar using while loop
            i=1
            while [ $i -le $dns_filled_length ]; do
                printf "#"
                i=$((i + 1))
            done
            
            # Only print "-" if not fully bootstrapped
            if [ "$dns_bootstrapped_percent" -lt 100 ]; then
                # Create empty bar using while loop
                i=1
                while [ $i -le $dns_empty_length ]; do
                    printf "-"
                    i=$((i + 1))
                done
            fi
            
            printf "] %s%%\n" "$dns_bootstrapped_percent"
        fi

        # Retry count
        sleep 1  # Reduced sleep for faster updates
        retries=$((retries + 1))
    done

    if [ $main_bootstrapped_percent -lt 100 ] || [ $dns_bootstrapped_percent -lt 100 ]; then
        echo "[TOR-VANGUARDS] One or both Tor instances did not bootstrap to 100% within the expected time. Exiting."
        printf "%s\n" "$dashes"
        return
    fi

    printf "%s\n" "$dashes"
    printf "[TOR-VANGUARDS] Both Tor instances are fully booted. Starting TOR Vanguards\n"
    printf "%s\n" "$dashes"
    # Vanguards auth: relies on Tor's CookieAuthentication (configured in make_torrc /
    # make_dns_torrc). Running as the tor user, vanguards' stem.controller.authenticate()
    # discovers the cookie via PROTOCOLINFO and authenticates without the cleartext password
    # ever appearing on argv. See _run_oneshot_vanguards (top-level helper).
    while true; do
        printf "%s\n" "$dashes"
        echo "[TOR-VANGUARDS] Updating Tor Vanguards..."
        printf "%s\n" "$dashes"
        sudo rm -r ./log/tor_circuit_refresh_log.txt > /dev/null 2>&1
        printf "%s\n" "$dashes"
        # Run vanguards for the first control port (9051) as tor user
        echo "[TOR-VANGUARDS] Running vanguards for control port 9051..."
        printf "%s\n" "$dashes"
        _run_oneshot_vanguards 9051 /var/lib/tor/vanguards/vanguards_9051.state
        local vanguards_pid1=$!
        CHILD_PIDS+=("$vanguards_pid1")
        sleep 5  # Short delay between runs
        printf "%s\n" "$dashes"
        # Run vanguards for the second control port (9054) as tor user
        echo "[TOR-VANGUARDS] Running vanguards for control port 9054..."
        printf "%s\n" "$dashes"
        _run_oneshot_vanguards 9054 /var/lib/tor/vanguards/vanguards_9054.state
        local vanguards_pid2=$!
        CHILD_PIDS+=("$vanguards_pid2")
        
        printf "%s\n" "$dashes"
        sleep 3600  # Sleep for 1 hour before updating Vanguards again
    done  
}
start_core() {
    _checkWireguard
    generate_awgd_values
	# Check if ADMINS.conf exists in ${WGD_CONF_PATH}
    if [ ! -f "$svr_config" ]; then
		printf "[WIREGATE] %s ${VPN_PROTO_TYPE} Configurations Missing, Creating ....\n" "$heavy_checkmark"
		set_proxy
		newconf_wgd
	else
		printf "[WIREGATE] %s Loading ${VPN_PROTO_TYPE} Configurations.\n" "$heavy_checkmark"
	fi
	
	# Re-assign config_files to ensure it includes any newly created configurations
	local config_files=$(secure_exec find ${WGD_CONF_PATH} -type f -name "*.conf")
	local iptable_dir="./iptable-rules"
	# Set file permissions
	secure_exec find ${WGD_CONF_PATH} -type f -name "*.conf" -exec chmod 600 {} \;
	secure_exec find "$iptable_dir" -type f -name "*.sh" -exec chmod +x {} \;
	
	printf "[WIREGATE] %s Starting ${VPN_PROTO_TYPE} Configurations.\n" "$heavy_checkmark"
	printf "%s\n" "$equals"

    #Creating Symbolic Links For AmneziaWG if Enabled
    
	for file in ${WGD_CONF_PATH}/*; do
    # Check if the symbolic link already exists
    if [ -L "/etc/amnezia/amneziawg/$(basename "$file")" ]; then
        echo "AmneziaWG Symbolic Links for $(basename "$file") already exists, skipping..."
        continue
    fi
    # Create the symbolic link if it doesn't exist
    sudo ln -s "$file" /etc/amnezia/amneziawg/
	done


	log_file="$log_dir/interface_startup_log_$(date +'%Y-%m-%d_%H-%M-%S').txt"
	wg_conf_path="${WGD_CONF_PATH}"

    # Start WireGuard for each config file
	# Loop over each .conf file in the specified directory
    for file in "$wg_conf_path"/*.conf; do
        # Get the configuration name (without the .conf extension)
        config_name=$(basename "$file" .conf)

        # Check if the config file contains AmneziaWG parameters
        if grep -q -E '^\s*(Jc|Jmin|Jmax|S1|S2|H1|H2|H3|H4)\s*=' "$file"; then
            tool="secure_exec awg-quick"
            echo "Detected AmneziaWG parameters in $file. Using awg-quick for $config_name." >> "$log_file"
        else
            tool="secure_exec wg-quick"
            echo "No AmneziaWG parameters detected in $file. Using wg-quick for $config_name." >> "$log_file"
        fi

        # Extract the IPv6 address from the configuration file
        ipv6_address=$(grep -E 'Address\s*=\s*.*,\s*([a-fA-F0-9:]+)' "$file" | sed -E 's/.*,\s*([a-fA-F0-9:]+)\/.*/\1/')

        # Bring the WireGuard interface up
        echo "Bringing up interface: $config_name using $tool" >> "$log_file"
        $tool up "$config_name" >> "$log_file" 2>&1

        # Patching for AmneziaWG IPv6
        # Check if an IPv6 address was found in the config
        if [ -n "$ipv6_address" ]; then
            echo "IPv6 address found: $ipv6_address for $config_name" >> "$log_file"

            # Remove any existing IPv6 addresses for the interface
            ip -6 addr flush dev "$config_name" >> "$log_file" 2>&1

            # Add the new IPv6 address to the interface
            echo "Adding IPv6 address $ipv6_address to $config_name" >> "$log_file"
            ip -6 addr add "$ipv6_address" dev "$config_name" >> "$log_file" 2>&1
        else
            echo "No IPv6 address found for $config_name, skipping IPv6 configuration." >> "$log_file"
        fi
    done
}
set_proxy () {
    if [[ "$WGD_TOR_PROXY" == "true" ]]; then
        postType="tor-post"
    elif [[ "$WGD_TOR_PROXY" == "false" ]]; then
        postType="post"
    fi

	AMDpostup="./iptable-rules/Admins/${postType}up.sh"
	GSTpostup="./iptable-rules/Guest/${postType}up.sh"
	LANpostup="./iptable-rules/LAN-only-users/postup.sh"
	MEMpostup="./iptable-rules/Members/${postType}up.sh"

	AMDpostdown="./iptable-rules/Admins/${postType}down.sh"
	GSTpostdown="./iptable-rules/Guest/${postType}down.sh"
	LANpostdown="./iptable-rules/LAN-only-users/postdown.sh"
	MEMpostdown="./iptable-rules/Members/${postType}down.sh"
}
newconf_wgd() {
  for i in {0..3}; do
    wg_config_zones "$i"
  done
}
wg_config_zones() {
  local index=$1
  local port=$((WGD_PORT_RANGE_STARTPORT + index))
  local private_key=$(secure_exec wg genkey)
  local public_key=$(echo "$private_key" | secure_exec wg pubkey)
  
  case $index in
    0)
      local config_file="${WGD_CONF_PATH}/ADMINS.conf"
      local address="10.0.0.1/24"
      local post_up="$AMDpostup"
      local pre_down="$AMDpostdown"
      ;;
    1)
      local config_file="${WGD_CONF_PATH}/MEMBERS.conf"
      local address="192.168.10.1/24"
      local post_up="$MEMpostup"
      local pre_down="$MEMpostdown"
      ;;
    2)
      local config_file="${WGD_CONF_PATH}/LANP2P.conf"
      local address="172.16.0.1/24"
      local post_up="$LANpostup"
      local pre_down="$LANpostdown"
      ;;
    3)
      local config_file="${WGD_CONF_PATH}/GUESTS.conf"
      local address="192.168.20.1/24"
      local post_up="$GSTpostup"
      local pre_down="$GSTpostdown"
      ;;
  esac

  cat <<EOF >"$config_file"
[Interface]
SaveConfig = true
PostUp =  $post_up
PreDown = $pre_down
ListenPort = $port
PrivateKey = $private_key
Address = $address
EOF

  if [[ "$AMNEZIA_WG" == "true" ]]; then
    echo "Jc = $WGD_JC" >> "$config_file"
    echo "Jmin = $WGD_JMIN" >> "$config_file"
    echo "Jmax = $WGD_JMAX" >> "$config_file"
    echo "S1 = $WGD_S1" >> "$config_file"
    echo "S2 = $WGD_S2" >> "$config_file"
    echo "H1 = $WGD_H1" >> "$config_file"
    echo "H2 = $WGD_H2" >> "$config_file"
    echo "H3 = $WGD_H3" >> "$config_file"
    echo "H4 = $WGD_H4" >> "$config_file"
    
    # Normalize CPS format function (convert raw hex 0x... to <b 0x...> format)
    normalize_cps_format() {
        local cps_value="$1"
        if [[ -z "$cps_value" ]]; then
            echo ""
            return
        fi
        
        # Trim whitespace (leading and trailing)
        cps_value=$(echo "$cps_value" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
        
        # If it's already in CPS tag format (contains < and >), return as-is
        if [[ "$cps_value" =~ \<.*\> ]]; then
            echo "$cps_value"
            return
        fi
        
        # Check if it's a raw hex value (starts with 0x)
        if [[ "$cps_value" =~ ^0x[0-9a-fA-F]+$ ]]; then
            # Remove the 0x prefix and wrap in <b 0x...> tag
            hex_content="${cps_value#0x}"
            echo "<b 0x${hex_content}>"
            return
        fi
        
        # If it doesn't match any known format, return as-is
        echo "$cps_value"
    }
    
    # Add I1-I5 if present (AmneziaWG 1.5)
    # Normalize raw hex values (0x...) to CPS tag format (<b 0x...>)
    if [[ -n "$WGD_I1" ]]; then
        normalized_i1=$(normalize_cps_format "$WGD_I1")
        echo "I1 = $normalized_i1" >> "$config_file"
    fi
    if [[ -n "$WGD_I2" ]]; then
        normalized_i2=$(normalize_cps_format "$WGD_I2")
        echo "I2 = $normalized_i2" >> "$config_file"
    fi
    if [[ -n "$WGD_I3" ]]; then
        normalized_i3=$(normalize_cps_format "$WGD_I3")
        echo "I3 = $normalized_i3" >> "$config_file"
    fi
    if [[ -n "$WGD_I4" ]]; then
        normalized_i4=$(normalize_cps_format "$WGD_I4")
        echo "I4 = $normalized_i4" >> "$config_file"
    fi
    if [[ -n "$WGD_I5" ]]; then
        normalized_i5=$(normalize_cps_format "$WGD_I5")
        echo "I5 = $normalized_i5" >> "$config_file"
    fi
  fi

  [ "$index" -eq 0 ] && make_master_config
}
make_master_config() {
    # Ensure necessary variables are set
    if [ -z "$svr_config" ]; then
        echo "[Error] Server configuration file path (\$svr_config) is not set."
        return 1
    fi

    # Create the master-key directory if it doesn't exist
    mkdir -p "master-key"

    # Check if the specified config file exists
    if [ -f "$svr_config" ]; then
        # Check if the master peer with IP 10.0.0.254/32 is already configured
        if grep -q "AllowedIPs = 10.0.0.254/32" "$svr_config"; then
            echo "[WIREGATE] Master Peer Already Exists, Skipping..."
            return 0
        fi
    else
        echo "[Error] Server configuration file ($svr_config) does not exist."
        return 1
    fi

    # Function to generate a new peer's public key
    generate_public_key() {
        local private_key="$1"
        echo "$private_key" | secure_exec wg pubkey
    }

    # Generate the new peer's private key, public key, and preshared key
    wg_private_key=$(secure_exec wg genkey)
    if [ -z "$wg_private_key" ]; then
        echo "[Error] Failed to generate ${VPN_PROTO_TYPE} private key."
        return 1
    fi

    peer_public_key=$(generate_public_key "$wg_private_key")
    preshared_key=$(secure_exec wg genpsk)

    # Add the peer to the WireGuard config file with the preshared key
    {
        echo -e "\n[Peer]"
        echo "#Name# = Master Key"
        echo "PublicKey = $peer_public_key"
        echo "PresharedKey = $preshared_key"
        echo "AllowedIPs = 10.0.0.254/32"
    } >> "$svr_config"

    # Extract the server's private key and generate its public key
    server_private_key=$(grep -E '^PrivateKey' "$svr_config" | awk '{print $NF}')
    if [ -z "$server_private_key" ]; then
        echo "[Error] Failed to extract server private key from configuration."
        return 1
    fi
    svrpublic_key=$(echo "$server_private_key" | secure_exec wg pubkey)

    # Generate the client config file
    {
        echo "[Interface]"
        echo "PrivateKey = $wg_private_key"
        echo "Address = 10.0.0.254/32"
        echo "DNS = 10.2.0.100,10.2.0.100"
        echo -e "MTU = 1420\n" 

        # Conditional block for AMNEZIA_WG
        if [ "$AMNEZIA_WG" == "true" ]; then
            echo "Jc = $WGD_JC"
            echo "Jmin = $WGD_JMIN"
            echo "Jmax = $WGD_JMAX"
            echo "S1 = $WGD_S1"
            echo "S2 = $WGD_S2"
            echo "H1 = $WGD_H1"
            echo "H2 = $WGD_H2"
            echo "H3 = $WGD_H3"
            echo "H4 = $WGD_H4"
            
            # Normalize CPS format function (convert raw hex 0x... to <b 0x...> format)
            normalize_cps_format() {
                local cps_value="$1"
                if [[ -z "$cps_value" ]]; then
                    echo ""
                    return
                fi
                
                # Trim whitespace (leading and trailing)
                cps_value=$(echo "$cps_value" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
                
                # If it's already in CPS tag format (contains < and >), return as-is
                if [[ "$cps_value" =~ \<.*\> ]]; then
                    echo "$cps_value"
                    return
                fi
                
                # Check if it's a raw hex value (starts with 0x)
                if [[ "$cps_value" =~ ^0x[0-9a-fA-F]+$ ]]; then
                    # Remove the 0x prefix and wrap in <b 0x...> tag
                    hex_content="${cps_value#0x}"
                    echo "<b 0x${hex_content}>"
                    return
                fi
                
                # If it doesn't match any known format, return as-is
                echo "$cps_value"
            }
            
            # Add I1-I5 if present (AmneziaWG 1.5)
            # Normalize raw hex values (0x...) to CPS tag format (<b 0x...>)
            if [[ -n "$WGD_I1" ]]; then
                normalized_i1=$(normalize_cps_format "$WGD_I1")
                echo "I1 = $normalized_i1"
            fi
            if [[ -n "$WGD_I2" ]]; then
                normalized_i2=$(normalize_cps_format "$WGD_I2")
                echo "I2 = $normalized_i2"
            fi
            if [[ -n "$WGD_I3" ]]; then
                normalized_i3=$(normalize_cps_format "$WGD_I3")
                echo "I3 = $normalized_i3"
            fi
            if [[ -n "$WGD_I4" ]]; then
                normalized_i4=$(normalize_cps_format "$WGD_I4")
                echo "I4 = $normalized_i4"
            fi
            if [[ -n "$WGD_I5" ]]; then
                normalized_i5=$(normalize_cps_format "$WGD_I5")
                echo "I5 = $normalized_i5"
            fi
            
            echo ""
        fi

        echo "[Peer]"
        echo "PublicKey = $svrpublic_key"
        echo "AllowedIPs = 0.0.0.0/0"
        echo "Endpoint = $WGD_REMOTE_ENDPOINT:$WGD_PORT_RANGE_STARTPORT"
        echo "PersistentKeepalive = 21"
        echo "PresharedKey = $preshared_key"
    } > "./master-key/master.conf"

	printf "[WIREGATE] %s ${VPN_PROTO_TYPE} Master configuration created successfully.\n" "$heavy_checkmark"
}
run_pre_install_setup(){

    # Create and set ownership for Tor directories

    sudo chmod -R 755 ${WGD_CONF_PATH}/

    # Load HFSC module at container startup and verify
    secure_exec modprobe sch_hfsc
    if secure_exec lsmod | secure_exec grep -q sch_hfsc; then
        echo "[TRAFFIC] sch_hfsc module loaded successfully"
    else
        echo "[TRAFFIC] WARNING: Failed to load sch_hfsc module, Kernel may not support it"
    fi


   # Loop over each .sh file in the directory and its subdirectories
    secure_exec find ./iptable-rules/ -type f -name "*.sh" | while read -r file; do
        # Check if the file contains the line with DNS_SERVER=${WGD_IPTABLES_DNS}
        if secure_exec grep -q "DNS_SERVER=\${WGD_IPTABLES_DNS}" "$file"; then
            # Replace the line with the current value of WGD_IPTABLES_DNS
            secure_exec sed -i "s|DNS_SERVER=\${WGD_IPTABLES_DNS}|DNS_SERVER=${WGD_IPTABLES_DNS}|" "$file"
        fi
    done

    secure_exec mkdir -p /etc/amnezia/amneziawg/
    if [[ ! -c /dev/net/tun ]]; then
    secure_exec mkdir -p /dev/net && secure_exec mknod /dev/net/tun c 10 200
    fi

    exit 0

}
run_pre_start_setup() {

	# Clean up old log files before starting
	cleanup_old_logs

	# Tor configuration layout:
	# - /WireGate/tor/* is authored by wiregate (generators + dashboard)
	# - /etc/tor/* is published for tor (root + publish helper), typically not writable by wiregate
	sudo mkdir -p /WireGate/tor /etc/tor 2>/dev/null || true
	sudo chown -R wiregate:wiregate /WireGate/tor 2>/dev/null || true
	sudo chmod 755 /WireGate/tor /etc/tor 2>/dev/null || true

	# Create and set ownership for Tor directories
	# Use sudo for creating system directories that require elevated privileges
	sudo mkdir -p /var/lib/tor /var/log/tor /var/lib/tor/vanguards 2>/dev/null || true
	sudo chown -R tor:tor /var/lib/tor/ 2>/dev/null || true
	sudo chown -R tor:tor /var/log/tor/ 2>/dev/null || true
	# Set /var/lib/tor to 750 (readable by tor group members like wiregate, but only tor user can write)
	sudo chmod 750 /var/lib/tor/ 2>/dev/null || true
	# Ensure vanguards subdirectory is writable by tor user
	sudo chown -R tor:tor /var/lib/tor/vanguards 2>/dev/null || true
	sudo chmod 700 /var/lib/tor/vanguards 2>/dev/null || true
	# Set /var/log/tor to 755 (readable by wiregate user to check for log files, but files owned by tor)
	sudo chmod 755 /var/log/tor/ 2>/dev/null || true

    start_core
    dashboard_start
    printf "%s\n" "$equals"
    printf "[WIREGATE] %s Dashboard Starting\n" "$heavy_checkmark"
    printf "%s\n" "$equals"
    sleep 3
    make_torrc
    make_dns_torrc
    publish_tor_configs
    run_tor_flux &
    init_tor_vanguards

}
metal_install() {
    printf "%s\n" "$equals"
    printf "[WIREGATE] Metal Install\n"
    printf "%s\n" "$equals"
    sudo make install
    sudo make clean
    printf "%s\n" "$equals"
    printf "[WIREGATE] Metal Install Complete\n"
    printf "%s\n" "$equals"
    run_pre_install_setup
}

if [ "$#" != 1 ]; then
    help
else
    if [ "$1" = "start" ]; then
        printf "%s\n" "$dashes"
        run_pre_start_setup
        printf "%s\n" "$dashes"
    elif [ "$1" = "stop" ]; then
        if check_dashboard_status; then
            printf "%s\n" "$dashes"
            stop_wiregate
            printf "[WIREGATE] Dashboard EXITED.\n"
            printf "%s\n" "$dashes"
        else
            printf "%s\n" "$dashes"
            printf "[WIREGATE] Dashboard is not running.\n"
            printf "%s\n" "$dashes"
        fi
    elif [ "$1" = "install" ]; then
        run_pre_install_setup 
    elif [ "$1" = "metal_install" ]; then
        metal_install
    fi
fi

