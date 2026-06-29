"""
Shared constants for the Tor integration.

Centralising these values keeps the route handlers, the service layer and the
bridge-refresh logic in agreement instead of repeating literals (plugin names,
BridgeDB URLs, control ports, the static snowflake bridge lines) across files.
"""

# Pluggable transports the dashboard understands and exposes in the UI.
TOR_PLUGINS = ('obfs4', 'webtunnel', 'snowflake')

# BridgeDB endpoints per pluggable transport. snowflake is intentionally absent:
# it ships with static bridge lines (SNOWFLAKE_BRIDGES) rather than a BridgeDB
# transport, so a refresh for snowflake is rejected as unsupported.
BRIDGEDB_URLS = {
    'obfs4': "https://bridges.torproject.org/bridges?transport=obfs4",
    'webtunnel': "https://bridges.torproject.org/bridges?transport=webtunnel",
}

# Tor control ports for the main and DNS instances, used by the liveness probe.
TOR_CONTROL_PORTS = {'main': 9051, 'dns': 9054}

# Directory Tor writes its logs to. The unprivileged `wiregate` user can read
# these directly, so log reads need no sudo helper.
TOR_LOG_DIR = "/var/log/tor"

# torflux opens raw netlink sockets and therefore requires root; the sudoers
# entry pins this absolute path as a whole-binary grant.
TORFLUX_BIN = '/WireGate/torflux'

# Static snowflake bridge lines (snowflake has no BridgeDB transport). Each entry
# is a complete torrc line including the trailing newline so it can be appended
# to an assembled config verbatim.
SNOWFLAKE_BRIDGES = [
    "Bridge snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478 utls-imitate=hellorandomizedalpn\n",
    "Bridge snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478 utls-imitate=hellorandomizedalpn\n",
]
