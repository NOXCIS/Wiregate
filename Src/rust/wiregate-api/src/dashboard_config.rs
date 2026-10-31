// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! `wg-dashboard.ini` manager, mirroring `modules/Config/DashboardConfig.py`.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use configparser::ini::Ini;
use serde_json::Value;

use crate::settings::Settings;

pub const HIDDEN_ATTRIBUTES: [&str; 3] = ["totp_key", "totp_pending_key", "auth_req"];

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Validation(String),
    #[error("cannot modify hidden attribute")]
    HiddenAttribute,
    #[error("configuration I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, ConfigError>;

fn default_value<'a>(settings: &'a Settings, section: &str, key: &str) -> Option<String> {
    let lower = key.to_ascii_lowercase();
    let value = match (section, lower.as_str()) {
        ("Account", "username") => settings.wgd_user.clone(),
        ("Account", "password") => settings.wgd_pass.clone(),
        ("Account", "enable_totp") => "false".into(),
        ("Account", "totp_verified") => "false".into(),
        ("Account", "totp_key") => random_base32(),
        ("Account", "totp_pending_key") => "".into(),
        ("Server", "wg_conf_path") => settings.wgd_conf_path.clone(),
        ("Server", "iptable_rules_path") => "./iptable-rules".into(),
        ("Server", "app_prefix") => settings.wgd_app_prefix.clone(),
        ("Server", "app_ip") => "0.0.0.0".into(),
        ("Server", "app_port") => settings.wgd_app_port.clone(),
        ("Server", "auth_req") => settings.wgd_auth_req.clone(),
        ("Server", "version") => settings.dashboard_version.clone(),
        ("Server", "dashboard_refresh_interval") => "60000".into(),
        ("Server", "dashboard_sort") => "status".into(),
        ("Server", "dashboard_theme") => "dark".into(),
        ("Server", "dashboard_api_key") => "false".into(),
        ("Server", "dashboard_language") => "en".into(),
        ("Peers", "peer_global_dns") => settings.wgd_global_dns.clone(),
        ("Peers", "peer_endpoint_allowed_ip") => settings.wgd_peer_endpoint_allowed_ip.clone(),
        ("Peers", "peer_display_mode") => "grid".into(),
        ("Peers", "remote_endpoint") => settings.wgd_remote_endpoint.clone(),
        ("Peers", "peer_mtu") => settings.wgd_mtu.clone(),
        ("Peers", "peer_keep_alive") => settings.wgd_keep_alive.clone(),
        ("Other", "welcome_session") => settings.wgd_welcome.clone(),
        ("Database", "redis_host") => settings.redis_host.clone(),
        ("Database", "redis_port") => settings.redis_port.to_string(),
        ("Database", "redis_db") => settings.redis_db.to_string(),
        ("Database", "redis_password") => settings.redis_password.clone(),
        ("Database", "postgres_host") => settings.postgres_host.clone(),
        ("Database", "postgres_port") => settings.postgres_port.to_string(),
        ("Database", "postgres_db") => settings.postgres_db.clone(),
        ("Database", "postgres_user") => settings.postgres_user.clone(),
        ("Database", "postgres_password") => settings.postgres_password.clone(),
        ("Database", "postgres_ssl_mode") => settings.postgres_ssl_mode.clone(),
        ("Database", "cache_enabled") => "true".into(),
        ("Database", "cache_ttl") => "300".into(),
        ("Email", "server") => "".into(),
        ("Email", "port") => "".into(),
        ("Email", "encryption") => "".into(),
        ("Email", "username") => "".into(),
        ("Email", "email_password") => "".into(),
        ("Email", "send_from") => "".into(),
        ("Email", "email_template") => "".into(),
        ("WireGuardConfiguration", "autostart") => "".into(),
        ("LDAP", "enabled") => "false".into(),
        ("LDAP", "server") => "".into(),
        ("LDAP", "port") => "389".into(),
        ("LDAP", "use_ssl") => "false".into(),
        ("LDAP", "bind_dn") => "".into(),
        ("LDAP", "bind_password") => "".into(),
        ("LDAP", "search_base") => "".into(),
        ("LDAP", "search_filter") => "(sAMAccountName=%%s)".into(),
        ("LDAP", "require_group") => "false".into(),
        ("LDAP", "group_dn") => "".into(),
        ("LDAP", "attr_username") => "sAMAccountName".into(),
        ("LDAP", "attr_email") => "mail".into(),
        ("LDAP", "attr_firstname") => "givenName".into(),
        ("LDAP", "attr_lastname") => "sn".into(),
        ("LDAP", "domain") => "".into(),
        _ => return None,
    };
    Some(value)
}

fn random_base32() -> String {
    use rand::RngCore;
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|byte| ALPHABET[(*byte as usize) & 31] as char)
        .collect()
}

pub fn generate_base32_secret() -> String {
    random_base32()
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Bool(value) => {
            if *value {
                "true".into()
            } else {
                "false".into()
            }
        }
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Null => String::new(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("||")
            .trim_matches('|')
            .to_string(),
        other => other.to_string(),
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "yes" | "true" | "on" => Some(true),
        "0" | "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

pub struct DashboardConfig {
    path: PathBuf,
    config: RwLock<Ini>,
    settings: Settings,
}

impl std::fmt::Debug for DashboardConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DashboardConfig")
            .field("path", &self.path)
            .finish()
    }
}

impl DashboardConfig {
    pub fn load(settings: Settings) -> Result<Self> {
        Self::from_path(settings.dashboard_conf.clone(), settings)
    }

    pub fn from_path(path: impl Into<PathBuf>, settings: Settings) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if !path.exists() {
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&path)?;
        }
        let mut ini = Ini::new();
        let _ = ini.load(&path);
        let manager = Self {
            path,
            config: RwLock::new(ini),
            settings,
        };
        manager.initialise_defaults()?;
        manager.set(
            "Server",
            "version",
            Value::String(manager.settings.dashboard_version.clone()),
        )?;
        manager.save()?;
        Ok(manager)
    }

    fn initialise_defaults(&self) -> Result<()> {
        let sections = [
            "Account",
            "Server",
            "Peers",
            "Other",
            "Database",
            "Email",
            "WireGuardConfiguration",
            "LDAP",
        ];
        let known_keys: &[(&str, &[&str])] = &[
            (
                "Account",
                &[
                    "username",
                    "password",
                    "enable_totp",
                    "totp_verified",
                    "totp_key",
                    "totp_pending_key",
                ],
            ),
            (
                "Server",
                &[
                    "wg_conf_path",
                    "iptable_rules_path",
                    "app_prefix",
                    "app_ip",
                    "app_port",
                    "auth_req",
                    "version",
                    "dashboard_refresh_interval",
                    "dashboard_sort",
                    "dashboard_theme",
                    "dashboard_api_key",
                    "dashboard_language",
                ],
            ),
            (
                "Peers",
                &[
                    "peer_global_dns",
                    "peer_endpoint_allowed_ip",
                    "peer_display_mode",
                    "remote_endpoint",
                    "peer_mtu",
                    "peer_keep_alive",
                ],
            ),
            ("Other", &["welcome_session"]),
            (
                "Database",
                &[
                    "redis_host",
                    "redis_port",
                    "redis_db",
                    "redis_password",
                    "postgres_host",
                    "postgres_port",
                    "postgres_db",
                    "postgres_user",
                    "postgres_password",
                    "postgres_ssl_mode",
                    "cache_enabled",
                    "cache_ttl",
                ],
            ),
            (
                "Email",
                &[
                    "server",
                    "port",
                    "encryption",
                    "username",
                    "email_password",
                    "send_from",
                    "email_template",
                ],
            ),
            ("WireGuardConfiguration", &["autostart"]),
            (
                "LDAP",
                &[
                    "enabled",
                    "server",
                    "port",
                    "use_ssl",
                    "bind_dn",
                    "bind_password",
                    "search_base",
                    "search_filter",
                    "require_group",
                    "group_dn",
                    "attr_username",
                    "attr_email",
                    "attr_firstname",
                    "attr_lastname",
                    "domain",
                ],
            ),
        ];
        let mut config = self.config.write().expect("config lock poisoned");
        for section in sections {
            let keys = known_keys
                .iter()
                .find(|(name, _)| *name == section)
                .map(|(_, keys)| *keys)
                .unwrap_or(&[]);
            for key in keys {
                if config.get(section, key).is_none() {
                    if let Some(value) = default_value(&self.settings, section, key) {
                        config.set(section, key, Some(value));
                    }
                }
            }
            // Preserve empty sections that Python creates via defaults.
            if config.get_map_ref().get(section).is_none() {
                config.set(section, "__placeholder", None);
                config.remove_key(section, "__placeholder");
            }
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn get_raw(&self, section: &str, key: &str) -> Option<String> {
        self.config
            .read()
            .expect("config lock poisoned")
            .get(section, key)
    }

    /// Typed configuration access matching Python's `GetConfig`.
    pub fn get(&self, section: &str, key: &str, masked: bool) -> Option<Value> {
        let raw = self.get_raw(section, key)?;
        let lower = key.to_ascii_lowercase();
        if let Some(boolean) = parse_bool(&raw) {
            return Some(Value::Bool(boolean));
        }
        if section == "WireGuardConfiguration" && lower == "autostart" {
            return Some(Value::Array(
                raw.split("||")
                    .filter(|item| !item.is_empty())
                    .map(|item| Value::String(item.to_string()))
                    .collect(),
            ));
        }
        if section == "Database"
            && matches!(lower.as_str(), "redis_password" | "postgres_password")
            && masked
        {
            return Some(Value::String("***".into()));
        }
        if section == "Database"
            && matches!(
                lower.as_str(),
                "redis_port" | "redis_db" | "postgres_port" | "cache_ttl"
            )
        {
            if let Ok(number) = raw.trim().parse::<i64>() {
                return Some(Value::Number(number.into()));
            }
        }
        Some(Value::String(raw))
    }

    pub fn get_bool(&self, section: &str, key: &str) -> bool {
        matches!(self.get(section, key, true), Some(Value::Bool(true)))
    }

    pub fn get_string(&self, section: &str, key: &str) -> String {
        match self.get(section, key, true) {
            Some(Value::String(value)) => value,
            Some(Value::Number(value)) => value.to_string(),
            Some(Value::Bool(value)) => value.to_string(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("||"),
            _ => String::new(),
        }
    }

    pub fn set(&self, section: &str, key: &str, value: Value) -> Result<()> {
        self.set_internal(section, key, value, false)
    }

    pub fn set_initial(&self, section: &str, key: &str, value: Value) -> Result<()> {
        self.set_internal(section, key, value, true)
    }

    fn set_internal(&self, section: &str, key: &str, value: Value, initial: bool) -> Result<()> {
        let lower = key.to_ascii_lowercase();
        if HIDDEN_ATTRIBUTES.contains(&lower.as_str()) && !initial {
            return Err(ConfigError::HiddenAttribute);
        }
        if !initial {
            self.validate(section, key, &value)?;
        }
        let mut config = self.config.write().expect("config lock poisoned");
        config.set(section, key, Some(value_to_string(&value)));
        Ok(())
    }

    pub fn set_totp(&self, key: &str, value: impl Into<String>) -> Result<()> {
        if !matches!(
            key,
            "totp_key" | "totp_pending_key" | "totp_verified" | "enable_totp"
        ) {
            return Err(ConfigError::Validation(format!(
                "Key {key} is not a valid TOTP configuration key"
            )));
        }
        let mut config = self.config.write().expect("config lock poisoned");
        config.set("Account", key, Some(value.into()));
        Ok(())
    }

    pub fn set_account_password(&self, new_password: &str) -> Result<()> {
        let hash = bcrypt::hash(new_password, bcrypt::DEFAULT_COST)
            .map_err(|error| ConfigError::Validation(error.to_string()))?;
        self.set_initial("Account", "password", Value::String(hash))
    }

    pub fn set_database_password(&self, key: &str, new_password: &str) -> Result<()> {
        if !matches!(key, "redis_password" | "postgres_password") {
            return Err(ConfigError::Validation(format!(
                "unknown database password key {key}"
            )));
        }
        let hash = bcrypt::hash(new_password, bcrypt::DEFAULT_COST)
            .map_err(|error| ConfigError::Validation(error.to_string()))?;
        self.set_initial("Database", key, Value::String(hash))
    }

    fn validate(&self, section: &str, key: &str, value: &Value) -> Result<()> {
        let lower = key.to_ascii_lowercase();
        if let Value::String(text) = value {
            if text.is_empty() {
                return Err(ConfigError::Validation("Field cannot be empty!".into()));
            }
        }
        if lower == "peer_global_dns" {
            let text = value_to_string(value);
            if text.parse::<std::net::IpAddr>().is_err() {
                return Err(ConfigError::Validation(format!(
                    "{text} is not a valid DNS address"
                )));
            }
        }
        if lower == "peer_endpoint_allowed_ip" {
            let text = value_to_string(value);
            for item in text.split(',') {
                let item = item.trim();
                if item.parse::<ipnet::IpNet>().is_err() {
                    return Err(ConfigError::Validation(format!(
                        "{item} is not a valid network"
                    )));
                }
            }
        }
        if lower == "wg_conf_path" {
            let text = value_to_string(value);
            if !Path::new(&text).exists() {
                return Err(ConfigError::Validation(format!(
                    "{text} is not a valid path"
                )));
            }
        }
        if section == "Account" && lower == "password" {
            let object = value.as_object().ok_or_else(|| {
                ConfigError::Validation("password change requires an object".into())
            })?;
            let current = object
                .get("currentPassword")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let new = object
                .get("newPassword")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let repeat = object
                .get("repeatNewPassword")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let stored = self.get_string("Account", "password");
            if !verify_password(current, &stored) {
                return Err(ConfigError::Validation(
                    "Current password does not match.".into(),
                ));
            }
            if new != repeat {
                return Err(ConfigError::Validation("New passwords do not match".into()));
            }
        }
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        let rendered = self.config.read().expect("config lock poisoned").writes();
        wiregate_system::fsutil::atomic_write_sync(&self.path, rendered.as_bytes())
            .map_err(|error| ConfigError::Validation(error.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(0o600);
            let _ = std::fs::set_permissions(&self.path, permissions);
        }
        Ok(())
    }

    pub fn to_json(&self) -> serde_json::Map<String, Value> {
        const SECTIONS: [&str; 8] = [
            "Account",
            "Server",
            "Peers",
            "Other",
            "Database",
            "Email",
            "WireGuardConfiguration",
            "LDAP",
        ];
        let config = self.config.read().expect("config lock poisoned");
        let mut output = serde_json::Map::new();
        for section in SECTIONS {
            let Some((_, entries)) = config
                .get_map_ref()
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(section))
            else {
                continue;
            };
            let mut values = serde_json::Map::new();
            for key in entries.keys() {
                if HIDDEN_ATTRIBUTES.contains(&key.as_str()) {
                    continue;
                }
                if let Some(value) = self.get(section, key, true) {
                    values.insert(key.clone(), value);
                }
            }
            output.insert(section.to_string(), Value::Object(values));
        }
        output
    }
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    if stored.is_empty() {
        return false;
    }
    if stored.starts_with("$2b$") || stored.starts_with("$2a$") || stored.starts_with("$2y$") {
        bcrypt::verify(password, stored).unwrap_or(false)
    } else {
        constant_time_eq(password.as_bytes(), stored.as_bytes())
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST)
        .map_err(|error| ConfigError::Validation(error.to_string()))
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    left.ct_eq(right).into()
}

const COMMON_PASSWORDS: &[&str] = &[
    "password",
    "password123",
    "admin",
    "admin123",
    "12345678",
    "qwerty",
    "letmein",
    "welcome",
    "monkey",
    "1234567890",
    "password1",
    "123456",
    "admin1234",
    "root",
    "toor",
];

pub fn validate_password_policy(password: &str) -> std::result::Result<(), String> {
    if password.is_empty() {
        return Err("Password cannot be empty".into());
    }
    if password.chars().count() < 8 {
        return Err("Password must be at least 8 characters long".into());
    }
    if COMMON_PASSWORDS.contains(&password.to_ascii_lowercase().as_str()) {
        return Err("Password is too common. Please choose a stronger password".into());
    }
    let has_letter = password.chars().any(char::is_alphabetic);
    let has_number = password.chars().any(|character| character.is_ascii_digit());
    if !(has_letter && has_number) {
        return Err("Password must contain at least one letter and one number".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> (tempfile::TempDir, DashboardConfig) {
        let directory = tempfile::tempdir().unwrap();
        let settings = Settings::for_tests(directory.path().to_string_lossy().to_string());
        let config = DashboardConfig::load(settings).unwrap();
        (directory, config)
    }

    #[test]
    fn defaults_round_trip() {
        let (_directory, config) = manager();
        assert_eq!(config.get_string("Account", "username"), "admin");
        assert_eq!(config.get_string("Server", "version"), "3.0.0");
        assert!(!config.get_bool("LDAP", "enabled"));
        assert_eq!(config.get_string("Database", "redis_password"), "***");
        assert_eq!(config.get_string("Database", "redis_port"), "6379");
        assert!(config.get("Account", "totp_key", true).is_some());
        assert!(!config
            .to_json()
            .get("Account")
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("totp_key"));
    }

    #[test]
    fn password_policy_and_hashing() {
        assert!(validate_password_policy("admin").is_err());
        assert!(validate_password_policy("Hello World 1").is_ok());
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(verify_password("correct horse battery staple", &hash));
        assert!(!verify_password("wrong", &hash));
        assert!(verify_password("plain", "plain"));
    }

    #[test]
    fn persists_values() {
        let (directory, config) = manager();
        config
            .set("Server", "dashboard_language", Value::String("de".into()))
            .unwrap();
        config.save().unwrap();
        let settings = Settings::for_tests(directory.path().to_string_lossy().to_string());
        let changed = DashboardConfig::load(settings).unwrap();
        assert_eq!(changed.get_string("Server", "dashboard_language"), "de");
    }
}
