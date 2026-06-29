"""Configuration package for WireGate.

Environment-backed settings, dashboard configuration, SSL certificate
management, and backward-compatible constant re-exports.

New code should prefer ``from wiregate.modules.Config.Settings import settings``
and access ``settings.<name>``.  Existing ``from ..Config import <name>`` imports
continue to work unchanged via this module.
"""

from .Settings import settings

# Application / paths
DASHBOARD_VERSION: str = settings.dashboard_version
DASHBOARD_MODE: str = settings.dashboard_mode
CONFIGURATION_PATH: str = settings.configuration_path
DB_PATH: str = settings.db_path
DASHBOARD_CONF: str = settings.dashboard_conf

# WireGuard / dashboard defaults
WG_CONF_PATH = None  # mutable at runtime
UPDATE = None        # mutable at runtime
wgd_config_path: str = settings.wgd_conf_path
wgd_welcome: str = settings.wgd_welcome
wgd_app_port: str = settings.wgd_app_port
wgd_auth_req: str = settings.wgd_auth_req
wgd_user: str = settings.wgd_user
wgd_pass: str = settings.wgd_pass
wgd_global_dns: str = settings.wgd_global_dns
wgd_peer_endpoint_allowed_ip: str = settings.wgd_peer_endpoint_allowed_ip
wgd_keep_alive: str = settings.wgd_keep_alive
wgd_mtu: str = settings.wgd_mtu
wgd_remote_endpoint: str = settings.wgd_remote_endpoint
wgd_app_prefix: str = settings.wgd_app_prefix

# Tor paths (hard-coded constants, exposed for convenience)
TORRC_STAGE_PATH: str = settings.torrc_stage_path
DNS_TORRC_STAGE_PATH: str = settings.dns_torrc_stage_path
TORRC_PATH: str = settings.torrc_path
DNS_TORRC_PATH: str = settings.dns_torrc_path
PUBLISH_TOR_CONFIG_SCRIPT: str = settings.publish_tor_config_script
CAT_TOR_CONFIG_SCRIPT: str = settings.cat_tor_config_script

# Redis
redis_host: str = settings.redis_host
redis_port: int = settings.redis_port
redis_db: int = settings.redis_db
redis_password: str = settings.redis_password

# PostgreSQL
postgres_host: str = settings.postgres_host
postgres_port: int = settings.postgres_port
postgres_db: str = settings.postgres_db
postgres_user: str = settings.postgres_user
postgres_password: str = settings.postgres_password
postgres_ssl_mode: str = settings.postgres_ssl_mode

# Security
ALLOWED_ORIGINS: list[str] = settings.allowed_origins
MAX_REQUEST_SIZE: int = settings.max_request_size
RATE_LIMIT_REQUESTS: int = settings.rate_limit_requests
RATE_LIMIT_WINDOW: int = settings.rate_limit_window
BRUTE_FORCE_MAX_ATTEMPTS: int = settings.brute_force_max_attempts
BRUTE_FORCE_LOCKOUT_TIME: int = settings.brute_force_lockout_time
SESSION_TIMEOUT: int = settings.session_timeout
SECURE_SESSION: bool = settings.secure_session
DASHBOARD_TYPE: str = settings.dashboard_type
