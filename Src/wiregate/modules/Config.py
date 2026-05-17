import os
import sys
import socket
import logging

_config_logger = logging.getLogger('wiregate.config')

# Import Enviorment
DASHBOARD_VERSION = 'blowfish-beta-v5.0.0'
DASHBOARD_MODE = None
CONFIGURATION_PATH = os.getenv('CONFIGURATION_PATH', '.')
DB_PATH = os.path.join(CONFIGURATION_PATH, 'db')
if not os.path.isdir(DB_PATH):
    os.mkdir(DB_PATH)
DASHBOARD_CONF = os.path.join(CONFIGURATION_PATH, 'db', 'wg-dashboard.ini')
WG_CONF_PATH = None
UPDATE = None


# Tor configuration paths
#
# Security model:
# - Authoritative editable copies live under /WireGate/tor (owned by wiregate)
# - Published copies live under /etc/tor (owned by tor, not writable by wiregate)
TORRC_STAGE_PATH = "/WireGate/tor/torrc"
DNS_TORRC_STAGE_PATH = "/WireGate/tor/dnstorrc"

TORRC_PATH = "/etc/tor/torrc"
DNS_TORRC_PATH = "/etc/tor/dnstorrc"
PUBLISH_TOR_CONFIG_SCRIPT = "/WireGate/sbin/publish-tor-config.sh"
# cat-tor-config.sh is a tightly-scoped sudo helper that the dashboard uses
# to read the live /etc/tor/{torrc,dnstorrc} files. Tor's SAVECONF rewrites
# those files with mode 0600 after every vanguards / HUP cycle, so the
# unprivileged `wiregate` user cannot open them directly. The helper accepts
# only `main` or `dns` as an argument and refuses symlinks, keeping the
# corresponding sudoers entry principle-of-least-privilege.
CAT_TOR_CONFIG_SCRIPT = "/WireGate/sbin/cat-tor-config.sh"




wgd_config_path = os.environ.get('WGD_CONF_PATH') or "/etc/wireguard"
wgd_welcome = os.environ.get('WGD_WELCOME_SESSION') or "true"
wgd_app_port = os.environ.get('WGD_REMOTE_ENDPOINT_PORT') or "6060"
wgd_auth_req = os.environ.get('WGD_AUTH_REQ') or "true"
wgd_user = os.environ.get('WGD_USER') or "admin"
wgd_pass = os.environ.get('WGD_PASS') or "admin"
wgd_global_dns = os.environ.get('WGD_DNS') or "1.1.1.1"
wgd_peer_endpoint_allowed_ip = os.environ.get('WGD_PEER_ENDPOINT_ALLOWED_IP') or "0.0.0.0/0, ::/0"
wgd_keep_alive = os.environ.get('WGD_KEEP_ALIVE') or "21"
wgd_mtu = os.environ.get('WGD_MTU') or "1420"
wgd_remote_endpoint = os.environ.get('WGD_REMOTE_ENDPOINT') or "0.0.0.0"
wgd_app_prefix = os.environ.get('WGD_APP_PREFIX') or ""

if wgd_remote_endpoint == '0.0.0.0':
    try:
        # Get the default IP address using a socket trick
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("1.1.1.1", 80))  # Connecting to a public IP
            wgd_remote_endpoint = s.getsockname()[0]
    except Exception:
        wgd_remote_endpoint = '0.0.0.0'  # Fallback if socket fails

# Redis Database Settings
redis_host = os.getenv('REDIS_HOST', 'localhost')
redis_port = int(os.getenv('REDIS_PORT', '6379'))
redis_db = int(os.getenv('REDIS_DB', '0'))
redis_password = os.getenv('REDIS_PASSWORD')

# PostgreSQL Database Settings
postgres_host = os.getenv('POSTGRES_HOST', 'localhost')
postgres_port = int(os.getenv('POSTGRES_PORT', '5432'))
postgres_db = os.getenv('POSTGRES_DB', 'wiregate')
postgres_user = os.getenv('POSTGRES_USER', 'wiregate_user')
postgres_password = os.getenv('POSTGRES_PASSWORD', 'wiregate_postgres_password')
postgres_ssl_mode = os.getenv('POSTGRES_SSL_MODE', 'disable')

# Security Settings
DASHBOARD_MODE = os.getenv('DASHBOARD_MODE', 'development')  # development, production
ALLOWED_ORIGINS = os.getenv('ALLOWED_ORIGINS', '').split(',') if os.getenv('ALLOWED_ORIGINS') else []
MAX_REQUEST_SIZE = int(os.getenv('MAX_REQUEST_SIZE', '16777216'))  # 16MB default
RATE_LIMIT_REQUESTS = int(os.getenv('RATE_LIMIT_REQUESTS', '100'))  # requests per minute
RATE_LIMIT_WINDOW = int(os.getenv('RATE_LIMIT_WINDOW', '60'))  # seconds
BRUTE_FORCE_MAX_ATTEMPTS = int(os.getenv('BRUTE_FORCE_MAX_ATTEMPTS', '5'))  # max failed attempts
BRUTE_FORCE_LOCKOUT_TIME = int(os.getenv('BRUTE_FORCE_LOCKOUT_TIME', '900'))  # 15 minutes
SESSION_TIMEOUT = int(os.getenv('SESSION_TIMEOUT', '3600'))  # 1 hour
SECURE_SESSION = os.getenv('SECURE_SESSION', 'true').lower() == 'true'

# Database Type Settings
DASHBOARD_TYPE = os.getenv('DASHBOARD_TYPE', 'simple')  # simple (SQLite), scale (PostgreSQL + Redis)


def _warn_default_credentials():
    warnings = []
    fatal = []
    is_prod = DASHBOARD_MODE == 'production'

    if not os.environ.get('WGD_USER') and not os.environ.get('WGD_PASS'):
        msg = (
            "SECURITY WARNING: Using default admin credentials (admin/admin). "
            "Set WGD_USER and WGD_PASS environment variables for production."
        )
        warnings.append(msg)
        if is_prod:
            fatal.append(msg)
    elif not os.environ.get('WGD_PASS'):
        msg = (
            "SECURITY WARNING: Using default admin password. "
            "Set WGD_PASS environment variable for production."
        )
        warnings.append(msg)
        if is_prod:
            fatal.append(msg)

    if not os.environ.get('POSTGRES_PASSWORD') and DASHBOARD_TYPE.lower() == 'scale':
        msg = (
            "SECURITY WARNING: Using default PostgreSQL password. "
            "Set POSTGRES_PASSWORD environment variable for production."
        )
        warnings.append(msg)
        if is_prod:
            fatal.append(msg)

    if is_prod and not ALLOWED_ORIGINS:
        warnings.append(
            "SECURITY WARNING: ALLOWED_ORIGINS is empty in production mode. "
            "Set ALLOWED_ORIGINS environment variable to restrict CORS."
        )

    for w in warnings:
        _config_logger.warning(w)
        print(f"\033[93m{w}\033[0m", file=sys.stderr)

    if fatal:
        print(
            "\033[91mFATAL: Default credentials cannot be used in production mode "
            "(DASHBOARD_MODE=production). Set the required environment variables "
            "and restart.\033[0m",
            file=sys.stderr,
        )
        sys.exit(1)

_warn_default_credentials()
