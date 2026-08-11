"""Centralised environment-backed settings.

Provides a single, typed source of truth for configuration values read from
the environment. Modules that imported ``os.getenv(...)`` in scattered helpers
or class initialisers should prefer ``settings.<name>`` instead so that
defaults and coercion rules are defined in one place.
"""

from __future__ import annotations

import os
import socket
import sys
import logging
from dataclasses import dataclass, field

_log = logging.getLogger("wiregate.settings")


# ---- helper functions for env lookups ---------------------------------

def _str_env(name: str, default: str = "") -> str:
    return os.getenv(name, default)


def _bool_env(name: str, default: bool = False) -> bool:
    return os.getenv(name, str(default)).lower() in ("1", "true", "yes")


def _int_env(name: str, default: int) -> int:
    try:
        return int(os.getenv(name, str(default)))
    except (TypeError, ValueError):
        return default


def _float_env(name: str, default: float) -> float:
    try:
        return float(os.getenv(name, str(default)))
    except (TypeError, ValueError):
        return default


def _list_env(name: str, sep: str = ",") -> list[str]:
    raw = os.getenv(name)
    if not raw:
        return []
    return [item.strip() for item in raw.split(sep) if item.strip()]


def _detect_public_ip() -> str:
    """Best-effort detection of the primary public-facing IPv4 address."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.settimeout(2)
            s.connect(("1.1.1.1", 80))
            return s.getsockname()[0]
    except Exception:
        return "0.0.0.0"


# ---- dataclass --------------------------------------------------------

@dataclass(frozen=True)
class Settings:
    """WireGate settings backed by environment variables.

    Intended to be instantiated once at startup (e.g. ``settings = Settings()``)
    and then imported wherever needed.  The frozen dataclass prevents accidental
    mutation at runtime.
    """

    # ====================================================================
    # Application / paths
    # ====================================================================

    dashboard_version: str = "orangutan-v2.0.1"
    dashboard_mode: str = field(
        default_factory=lambda: _str_env("DASHBOARD_MODE", "development")
    )
    dashboard_type: str = field(
        default_factory=lambda: _str_env("DASHBOARD_TYPE", "simple")
    )

    configuration_path: str = field(
        default_factory=lambda: _str_env("CONFIGURATION_PATH", ".")
    )
    db_path: str = field(init=False)
    dashboard_conf: str = field(init=False)

    # ====================================================================
    # Dashboard / WireGuard defaults
    # ====================================================================

    wgd_conf_path: str = field(
        default_factory=lambda: _str_env("WGD_CONF_PATH", "/etc/wireguard")
    )
    wgd_welcome: str = field(
        default_factory=lambda: _str_env("WGD_WELCOME_SESSION", "true")
    )
    wgd_app_port: str = field(
        default_factory=lambda: _str_env("WGD_REMOTE_ENDPOINT_PORT", "6060")
    )
    wgd_auth_req: str = field(
        default_factory=lambda: _str_env("WGD_AUTH_REQ", "true")
    )
    wgd_user: str = field(
        default_factory=lambda: _str_env("WGD_USER", "admin")
    )
    wgd_pass: str = field(
        default_factory=lambda: _str_env("WGD_PASS", "admin")
    )
    wgd_global_dns: str = field(
        default_factory=lambda: _str_env("WGD_DNS", "1.1.1.1")
    )
    wgd_peer_endpoint_allowed_ip: str = field(
        default_factory=lambda: _str_env("WGD_PEER_ENDPOINT_ALLOWED_IP", "0.0.0.0/0, ::/0")
    )
    wgd_keep_alive: str = field(
        default_factory=lambda: _str_env("WGD_KEEP_ALIVE", "21")
    )
    wgd_mtu: str = field(
        default_factory=lambda: _str_env("WGD_MTU", "1420")
    )
    wgd_remote_endpoint: str = field(init=False)
    wgd_app_prefix: str = field(
        default_factory=lambda: _str_env("WGD_APP_PREFIX", "")
    )

    # ====================================================================
    # Tor paths (hard-coded constants, not env vars)
    # ====================================================================

    torrc_stage_path: str = "/WireGate/tor/torrc"
    dns_torrc_stage_path: str = "/WireGate/tor/dnstorrc"
    torrc_path: str = "/etc/tor/torrc"
    dns_torrc_path: str = "/etc/tor/dnstorrc"
    publish_tor_config_script: str = "/WireGate/sbin/publish-tor-config.sh"
    cat_tor_config_script: str = "/WireGate/sbin/cat-tor-config.sh"

    # ====================================================================
    # Redis
    # ====================================================================

    redis_host: str = field(
        default_factory=lambda: _str_env("REDIS_HOST", "localhost")
    )
    redis_port: int = field(
        default_factory=lambda: _int_env("REDIS_PORT", 6379)
    )
    redis_db: int = field(
        default_factory=lambda: _int_env("REDIS_DB", 0)
    )
    redis_password: str = field(
        default_factory=lambda: _str_env("REDIS_PASSWORD", "")
    )
    redis_timeout: int = field(
        default_factory=lambda: _int_env("REDIS_TIMEOUT", 5)
    )
    redis_max_connections: int = field(
        default_factory=lambda: _int_env("REDIS_MAX_CONNECTIONS", 100)
    )

    # ====================================================================
    # PostgreSQL
    # ====================================================================

    postgres_host: str = field(
        default_factory=lambda: _str_env("POSTGRES_HOST", "localhost")
    )
    postgres_port: int = field(
        default_factory=lambda: _int_env("POSTGRES_PORT", 5432)
    )
    postgres_db: str = field(
        default_factory=lambda: _str_env("POSTGRES_DB", "wiregate")
    )
    postgres_user: str = field(
        default_factory=lambda: _str_env("POSTGRES_USER", "wiregate_user")
    )
    postgres_password: str = field(
        default_factory=lambda: _str_env("POSTGRES_PASSWORD", "wiregate_postgres_password")
    )
    postgres_ssl_mode: str = field(
        default_factory=lambda: _str_env("POSTGRES_SSL_MODE", "disable")
    )

    # ====================================================================
    # Security
    # ====================================================================

    allowed_origins: list[str] = field(
        default_factory=lambda: _list_env("ALLOWED_ORIGINS")
    )
    max_request_size: int = field(
        default_factory=lambda: _int_env("MAX_REQUEST_SIZE", 16_777_216)
    )

    rate_limit_requests: int = field(
        default_factory=lambda: _int_env("RATE_LIMIT_REQUESTS", 100)
    )
    rate_limit_window: int = field(
        default_factory=lambda: _int_env("RATE_LIMIT_WINDOW", 60)
    )
    brute_force_max_attempts: int = field(
        default_factory=lambda: _int_env("BRUTE_FORCE_MAX_ATTEMPTS", 5)
    )
    brute_force_lockout_time: int = field(
        default_factory=lambda: _int_env("BRUTE_FORCE_LOCKOUT_TIME", 900)
    )
    session_timeout: int = field(
        default_factory=lambda: _int_env("SESSION_TIMEOUT", 3600)
    )
    secure_session: bool = field(
        default_factory=lambda: _bool_env("SECURE_SESSION", True)
    )

    # ====================================================================
    # Rate limiting (fine-grained) — keep original names for back-compat
    # ====================================================================

    distributed_rate_limit_enabled: bool = field(
        default_factory=lambda: _bool_env("DISTRIBUTED_RATE_LIMIT_ENABLED", True)
    )
    redis_cluster_enabled: bool = field(
        default_factory=lambda: _bool_env("REDIS_CLUSTER_ENABLED", False)
    )
    redis_cluster_nodes: list[str] = field(
        default_factory=lambda: _list_env("REDIS_CLUSTER_NODES")
    )

    api_rate_limit: int = field(
        default_factory=lambda: _int_env("API_RATE_LIMIT", 100)
    )
    auth_rate_limit: int = field(
        default_factory=lambda: _int_env("AUTH_RATE_LIMIT", 5)
    )
    burst_rate_limit: int = field(
        default_factory=lambda: _int_env("BURST_RATE_LIMIT", 25)
    )
    burst_window: int = field(
        default_factory=lambda: _int_env("BURST_WINDOW", 60)
    )

    sliding_window_enabled: bool = field(
        default_factory=lambda: _bool_env("SLIDING_WINDOW_ENABLED", True)
    )
    burst_protection_enabled: bool = field(
        default_factory=lambda: _bool_env("BURST_PROTECTION_ENABLED", True)
    )
    adaptive_limits_enabled: bool = field(
        default_factory=lambda: _bool_env("ADAPTIVE_LIMITS_ENABLED", False)
    )
    geo_distributed_enabled: bool = field(
        default_factory=lambda: _bool_env("GEO_DISTRIBUTED_ENABLED", False)
    )

    rate_limit_metrics_enabled: bool = field(
        default_factory=lambda: _bool_env("RATE_LIMIT_METRICS_ENABLED", True)
    )
    rate_limit_alert_threshold: float = field(
        default_factory=lambda: _float_env("RATE_LIMIT_ALERT_THRESHOLD", 0.8)
    )
    rate_limit_cleanup_interval: int = field(
        default_factory=lambda: _int_env("RATE_LIMIT_CLEANUP_INTERVAL", 300)
    )

    # ====================================================================
    # Cloudflare Zero Trust (optional — see Docs/CLOUDFLARE_ZERO_TRUST.md)
    # ====================================================================

    cf_api_token: str = field(
        default_factory=lambda: _str_env("CF_API_TOKEN", "")
    )
    cf_account_id: str = field(
        default_factory=lambda: _str_env("CF_ACCOUNT_ID", "")
    )
    cf_zone_id: str = field(
        default_factory=lambda: _str_env("CF_ZONE_ID", "")
    )
    cf_tunnel_token: str = field(
        default_factory=lambda: _str_env("CF_TUNNEL_TOKEN", "")
    )
    cf_enc_key: str = field(
        default_factory=lambda: _str_env("CF_ENC_KEY", "")
    )

    # ====================================================================
    # Deployment / testing
    # ====================================================================

    testing_mode: bool = field(
        default_factory=lambda: _bool_env("TESTING_MODE", False)
    )
    wiregate_migrations_dir: str = field(
        default_factory=lambda: _str_env("WIREGATE_MIGRATIONS_DIR", "")
    )
    wiregate_alembic_ini: str = field(
        default_factory=lambda: _str_env("WIREGATE_ALEMBIC_INI", "")
    )

    # SSL certificate paths (environment overrides for custom cert locations)
    ssl_certfile: str = field(
        default_factory=lambda: _str_env("SSL_CERTFILE", "")
    )
    ssl_keyfile: str = field(
        default_factory=lambda: _str_env("SSL_KEYFILE", "")
    )

    # ====================================================================
    # Post-init: computed fields and side-effect warnings
    # ====================================================================

    def __post_init__(self) -> None:
        # Derived paths
        object.__setattr__(self, "db_path", os.path.join(self.configuration_path, "db"))
        object.__setattr__(self, "dashboard_conf",
                           os.path.join(self.configuration_path, "db", "wg-dashboard.ini"))

        # Auto-detect public endpoint if the user left it at 0.0.0.0
        raw_endpoint = _str_env("WGD_REMOTE_ENDPOINT", "0.0.0.0")
        if raw_endpoint == "0.0.0.0":
            raw_endpoint = _detect_public_ip()
        object.__setattr__(self, "wgd_remote_endpoint", raw_endpoint)

        # Ensure DB directory exists
        if not os.path.isdir(self.db_path):
            try:
                os.mkdir(self.db_path)
            except OSError as exc:
                _log.error("Cannot create DB path %s: %s", self.db_path, exc)

        # Warn about insecure defaults
        self._warn_default_credentials()

    def _warn_default_credentials(self) -> None:
        """Log (and in production mode fatal-exit) for weak credential defaults."""
        warnings: list[str] = []
        fatal: list[str] = []
        is_prod = self.dashboard_mode == "production"

        if not os.environ.get("WGD_USER") and not os.environ.get("WGD_PASS"):
            msg = (
                "SECURITY WARNING: Using default admin credentials (admin/admin). "
                "Set WGD_USER and WGD_PASS environment variables for production."
            )
            warnings.append(msg)
            if is_prod:
                fatal.append(msg)
        elif not os.environ.get("WGD_PASS"):
            msg = (
                "SECURITY WARNING: Using default admin password. "
                "Set WGD_PASS environment variable for production."
            )
            warnings.append(msg)
            if is_prod:
                fatal.append(msg)

        if not os.environ.get("POSTGRES_PASSWORD") and self.dashboard_type.lower() == "scale":
            msg = (
                "SECURITY WARNING: Using default PostgreSQL password. "
                "Set POSTGRES_PASSWORD environment variable for production."
            )
            warnings.append(msg)
            if is_prod:
                fatal.append(msg)

        if is_prod and not self.allowed_origins:
            warnings.append(
                "SECURITY WARNING: ALLOWED_ORIGINS is empty in production mode. "
                "Set ALLOWED_ORIGINS environment variable to restrict CORS."
            )

        for w in warnings:
            _log.warning(w)
            print(f"\033[93m{w}\033[0m", file=sys.stderr)

        if fatal:
            print(
                "\033[91mFATAL: Default credentials cannot be used in production mode "
                "(DASHBOARD_MODE=production). Set the required environment variables "
                "and restart.\033[0m",
                file=sys.stderr,
            )
            sys.exit(1)


# ---- singleton --------------------------------------------------------

settings = Settings()
