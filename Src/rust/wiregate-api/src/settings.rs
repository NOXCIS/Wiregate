// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Environment-backed settings, mirroring `modules/Config/Settings.py`.

use std::net::UdpSocket;
use std::path::PathBuf;

pub const DASHBOARD_VERSION: &str = "3.0.0";

fn env_str(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn env_bool(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(value) => matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}

fn env_int(name: &str, default: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

fn env_float(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

fn env_list(name: &str) -> Vec<String> {
    std::env::var(name)
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn detect_public_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("1.1.1.1:80")?;
            socket.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "0.0.0.0".to_string())
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub dashboard_version: String,
    pub dashboard_mode: String,
    pub dashboard_type: String,
    pub configuration_path: String,
    pub db_path: PathBuf,
    pub dashboard_conf: PathBuf,

    pub wgd_conf_path: String,
    pub wgd_welcome: String,
    pub wgd_app_port: String,
    pub wgd_auth_req: String,
    pub wgd_user: String,
    pub wgd_pass: String,
    pub wgd_global_dns: String,
    pub wgd_peer_endpoint_allowed_ip: String,
    pub wgd_keep_alive: String,
    pub wgd_mtu: String,
    pub wgd_remote_endpoint: String,
    pub wgd_app_prefix: String,

    pub torrc_stage_path: String,
    pub dns_torrc_stage_path: String,
    pub torrc_path: String,
    pub dns_torrc_path: String,
    pub publish_tor_config_script: String,
    pub cat_tor_config_script: String,

    pub redis_host: String,
    pub redis_port: i64,
    pub redis_db: i64,
    pub redis_password: String,
    pub redis_timeout: i64,
    pub redis_max_connections: i64,

    pub postgres_host: String,
    pub postgres_port: i64,
    pub postgres_db: String,
    pub postgres_user: String,
    pub postgres_password: String,
    pub postgres_ssl_mode: String,

    pub allowed_origins: Vec<String>,
    pub max_request_size: usize,
    pub rate_limit_requests: i64,
    pub rate_limit_window: i64,
    pub brute_force_max_attempts: i64,
    pub brute_force_lockout_time: i64,
    pub session_timeout: i64,
    pub secure_session: bool,

    pub distributed_rate_limit_enabled: bool,
    pub redis_cluster_enabled: bool,
    pub redis_cluster_nodes: Vec<String>,
    pub api_rate_limit: i64,
    pub auth_rate_limit: i64,
    pub burst_rate_limit: i64,
    pub burst_window: i64,
    pub sliding_window_enabled: bool,
    pub burst_protection_enabled: bool,
    pub adaptive_limits_enabled: bool,
    pub geo_distributed_enabled: bool,
    pub rate_limit_metrics_enabled: bool,
    pub rate_limit_alert_threshold: f64,
    pub rate_limit_cleanup_interval: i64,

    pub cf_api_token: String,
    pub cf_account_id: String,
    pub cf_zone_id: String,
    pub cf_tunnel_token: String,
    pub cf_enc_key: String,

    pub testing_mode: bool,
    pub wiregate_migrations_dir: String,
    pub wiregate_alembic_ini: String,
    pub ssl_certfile: String,
    pub ssl_keyfile: String,
}

impl Default for Settings {
    fn default() -> Self {
        let configuration_path = env_str("CONFIGURATION_PATH", ".");
        let db_path = PathBuf::from(&configuration_path).join("db");
        let _ = std::fs::create_dir_all(&db_path);
        let dashboard_conf = db_path.join("wg-dashboard.ini");
        let mut remote_endpoint = env_str("WGD_REMOTE_ENDPOINT", "0.0.0.0");
        if remote_endpoint == "0.0.0.0" {
            remote_endpoint = detect_public_ip();
        }

        Self {
            dashboard_version: DASHBOARD_VERSION.to_string(),
            dashboard_mode: env_str("DASHBOARD_MODE", "development"),
            dashboard_type: env_str("DASHBOARD_TYPE", "simple"),
            configuration_path,
            db_path,
            dashboard_conf,

            wgd_conf_path: env_str("WGD_CONF_PATH", &env_str("WGDCONF_PATH", "/etc/wireguard")),
            wgd_welcome: env_str("WGD_WELCOME_SESSION", "true"),
            wgd_app_port: env_str("WGD_REMOTE_ENDPOINT_PORT", "6060"),
            wgd_auth_req: env_str("WGD_AUTH_REQ", "true"),
            wgd_user: env_str("WGD_USER", "admin"),
            wgd_pass: env_str("WGD_PASS", "admin"),
            wgd_global_dns: env_str("WGD_DNS", "1.1.1.1"),
            wgd_peer_endpoint_allowed_ip: env_str(
                "WGD_PEER_ENDPOINT_ALLOWED_IP",
                "0.0.0.0/0, ::/0",
            ),
            wgd_keep_alive: env_str("WGD_KEEP_ALIVE", "21"),
            wgd_mtu: env_str("WGD_MTU", "1420"),
            wgd_remote_endpoint: remote_endpoint,
            wgd_app_prefix: env_str("WGD_APP_PREFIX", ""),

            torrc_stage_path: "/WireGate/tor/torrc".into(),
            dns_torrc_stage_path: "/WireGate/tor/dnstorrc".into(),
            torrc_path: "/etc/tor/torrc".into(),
            dns_torrc_path: "/etc/tor/dnstorrc".into(),
            publish_tor_config_script: "/WireGate/sbin/publish-tor-config.sh".into(),
            cat_tor_config_script: "/WireGate/sbin/cat-tor-config.sh".into(),

            redis_host: env_str("REDIS_HOST", "localhost"),
            redis_port: env_int("REDIS_PORT", 6379),
            redis_db: env_int("REDIS_DB", 0),
            redis_password: env_str("REDIS_PASSWORD", ""),
            redis_timeout: env_int("REDIS_TIMEOUT", 5),
            redis_max_connections: env_int("REDIS_MAX_CONNECTIONS", 100),

            postgres_host: env_str("POSTGRES_HOST", "localhost"),
            postgres_port: env_int("POSTGRES_PORT", 5432),
            postgres_db: env_str("POSTGRES_DB", "wiregate"),
            postgres_user: env_str("POSTGRES_USER", "wiregate_user"),
            postgres_password: env_str("POSTGRES_PASSWORD", "wiregate_postgres_password"),
            postgres_ssl_mode: env_str("POSTGRES_SSL_MODE", "disable"),

            allowed_origins: env_list("ALLOWED_ORIGINS"),
            max_request_size: env_int("MAX_REQUEST_SIZE", 16_777_216) as usize,
            rate_limit_requests: env_int("RATE_LIMIT_REQUESTS", 100),
            rate_limit_window: env_int("RATE_LIMIT_WINDOW", 60),
            brute_force_max_attempts: env_int("BRUTE_FORCE_MAX_ATTEMPTS", 5),
            brute_force_lockout_time: env_int("BRUTE_FORCE_LOCKOUT_TIME", 900),
            session_timeout: env_int("SESSION_TIMEOUT", 3600),
            secure_session: env_bool("SECURE_SESSION", true),

            distributed_rate_limit_enabled: env_bool("DISTRIBUTED_RATE_LIMIT_ENABLED", true),
            redis_cluster_enabled: env_bool("REDIS_CLUSTER_ENABLED", false),
            redis_cluster_nodes: env_list("REDIS_CLUSTER_NODES"),
            api_rate_limit: env_int("API_RATE_LIMIT", 100),
            auth_rate_limit: env_int("AUTH_RATE_LIMIT", 5),
            burst_rate_limit: env_int("BURST_RATE_LIMIT", 25),
            burst_window: env_int("BURST_WINDOW", 60),
            sliding_window_enabled: env_bool("SLIDING_WINDOW_ENABLED", true),
            burst_protection_enabled: env_bool("BURST_PROTECTION_ENABLED", true),
            adaptive_limits_enabled: env_bool("ADAPTIVE_LIMITS_ENABLED", false),
            geo_distributed_enabled: env_bool("GEO_DISTRIBUTED_ENABLED", false),
            rate_limit_metrics_enabled: env_bool("RATE_LIMIT_METRICS_ENABLED", true),
            rate_limit_alert_threshold: env_float("RATE_LIMIT_ALERT_THRESHOLD", 0.8),
            rate_limit_cleanup_interval: env_int("RATE_LIMIT_CLEANUP_INTERVAL", 300),

            cf_api_token: env_str("CF_API_TOKEN", ""),
            cf_account_id: env_str("CF_ACCOUNT_ID", ""),
            cf_zone_id: env_str("CF_ZONE_ID", ""),
            cf_tunnel_token: env_str("CF_TUNNEL_TOKEN", ""),
            cf_enc_key: env_str("CF_ENC_KEY", ""),

            testing_mode: env_bool("TESTING_MODE", false),
            wiregate_migrations_dir: env_str("WIREGATE_MIGRATIONS_DIR", ""),
            wiregate_alembic_ini: env_str("WIREGATE_ALEMBIC_INI", ""),
            ssl_certfile: env_str("SSL_CERTFILE", ""),
            ssl_keyfile: env_str("SSL_KEYFILE", ""),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        Self::default()
    }

    /// Settings matching the Python test defaults, with no host network probing.
    pub fn for_tests(configuration_path: impl Into<String>) -> Self {
        let mut settings = Self::default();
        settings.configuration_path = configuration_path.into();
        settings.db_path = PathBuf::from(&settings.configuration_path).join("db");
        let _ = std::fs::create_dir_all(&settings.db_path);
        settings.dashboard_conf = settings.db_path.join("wg-dashboard.ini");
        settings.wgd_remote_endpoint = "127.0.0.1".into();
        settings
    }

    pub fn session_timeout(&self) -> i64 {
        self.session_timeout.max(60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_defaults_are_stable() {
        let settings = Settings::for_tests("/tmp/wiregate-settings-test");
        assert_eq!(settings.dashboard_version, DASHBOARD_VERSION);
        assert_eq!(settings.wgd_user, "admin");
        assert!(settings.dashboard_conf.ends_with("db/wg-dashboard.ini"));
    }
}
