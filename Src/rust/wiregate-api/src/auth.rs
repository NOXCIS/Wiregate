// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Authentication: API keys, brute-force lockout, rate limits, TOTP and request extractors.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use chrono::{NaiveDateTime, Utc};
use serde_json::{json, Map, Value};
use wiregate_store::{records, Store};

use crate::dashboard_config::verify_password;
use crate::session::{api_key_prefix, constant_time_equal, random_api_key, SessionHandle};
use crate::settings::Settings;
use crate::state::AppState;

pub const API_KEY_HEADER: &str = "wg-dashboard-apikey";
pub const CSRF_HEADER: &str = "x-csrf-token";

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub username: String,
    pub authenticated: bool,
    pub api_key: bool,
    pub session_id: Option<String>,
    pub user_data: Option<Value>,
}

impl AuthUser {
    pub fn as_json(&self) -> Value {
        json!({
            "username": self.username,
            "authenticated": self.authenticated,
            "api_key": self.api_key,
            "session_id": self.session_id,
            "user_data": self.user_data,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct RateLimitInfo {
    pub limited: bool,
    pub limit: i64,
    pub current_requests: i64,
    pub reset_time: i64,
    pub window: i64,
}

pub struct AuthService {
    settings: Settings,
    store: Arc<Store>,
    api_keys: RwLock<Vec<ApiKey>>,
    rate_limits: Mutex<HashMap<String, Vec<Instant>>>,
    failures: Mutex<HashMap<String, (i64, i64)>>,
}

#[derive(Debug, Clone)]
pub struct ApiKey {
    pub key_id: String,
    pub key_hash: String,
    pub created_at: Option<String>,
    pub expired_at: Option<String>,
}

impl ApiKey {
    pub fn to_json(&self) -> Value {
        json!({
            "Key": self.key_id,
            "CreatedAt": self.created_at,
            "ExpiredAt": self.expired_at,
        })
    }
}

impl AuthService {
    pub fn new(settings: Settings, store: Arc<Store>) -> Self {
        Self {
            settings,
            store,
            api_keys: RwLock::new(Vec::new()),
            rate_limits: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub async fn initialize(&self) {
        let _ = self.refresh_api_keys().await;
    }

    pub async fn refresh_api_keys(&self) -> Result<Vec<ApiKey>, wiregate_store::StoreError> {
        let rows = self.store.list(&records::api_keys_table()).await?;
        let now = Utc::now().naive_utc();
        let mut keys = Vec::new();
        for row in rows {
            let key_hash = row
                .get("KeyHash")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if key_hash.is_empty() || key_hash == "LEGACY_EXPIRED" {
                continue;
            }
            let expired_at = row
                .get("ExpiredAt")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if let Some(expired) = expired_at.as_deref() {
                if let Some(timestamp) = parse_timestamp(expired) {
                    if timestamp <= now {
                        continue;
                    }
                }
            }
            keys.push(ApiKey {
                key_id: row
                    .get("KeyId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                key_hash,
                created_at: row
                    .get("CreatedAt")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                expired_at,
            });
        }
        keys.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        *self.api_keys.write().expect("api key lock poisoned") = keys.clone();
        Ok(keys)
    }

    pub fn cached_api_keys(&self) -> Vec<ApiKey> {
        self.api_keys.read().expect("api key lock poisoned").clone()
    }

    pub async fn verify_api_key(&self, provided: &str) -> bool {
        let hashes: Vec<String> = self
            .api_keys
            .read()
            .expect("api key lock poisoned")
            .iter()
            .map(|key| key.key_hash.clone())
            .collect();
        if provided.is_empty() || hashes.is_empty() {
            return false;
        }
        let provided = provided.to_string();
        tokio::task::spawn_blocking(move || {
            hashes.iter().any(|hash| verify_password(&provided, hash))
        })
        .await
        .unwrap_or(false)
    }

    pub async fn create_api_key(&self, expired_at: Option<String>) -> Result<String, ApiKeyError> {
        let key = random_api_key();
        let key_id = api_key_prefix(&key);
        let hash = bcrypt::hash(&key, bcrypt::DEFAULT_COST)
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        let created_at = current_timestamp();
        let record = json!({
            "KeyId": key_id,
            "KeyHash": hash,
            "CreatedAt": created_at,
            "ExpiredAt": expired_at,
        });
        self.store
            .upsert(&records::api_keys_table(), record.as_object().unwrap())
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        let _ = self.refresh_api_keys().await;
        Ok(key)
    }

    pub async fn delete_api_key(&self, key_id: &str) -> Result<bool, ApiKeyError> {
        let active = self.refresh_api_keys().await.unwrap_or_default();
        let matched = active
            .iter()
            .find(|key| key.key_id == key_id || key.key_id.starts_with(key_id))
            .map(|key| key.key_id.clone());
        let Some(matched) = matched else {
            return Ok(false);
        };
        let record = json!({
            "KeyId": matched,
            "ExpiredAt": current_timestamp(),
        });
        self.store
            .update(
                &records::api_keys_table(),
                &matched,
                record.as_object().unwrap(),
            )
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        let _ = self.refresh_api_keys().await;
        Ok(true)
    }

    /// Sliding-window rate limit. Returns the current state and records the hit.
    pub fn hit_rate_limit(&self, identifier: &str, limit: i64, window: i64) -> RateLimitInfo {
        let now = Instant::now();
        let window_duration = Duration::from_secs(window.max(1) as u64);
        let mut limits = self.rate_limits.lock().expect("rate limit lock poisoned");
        let entries = limits.entry(identifier.to_string()).or_default();
        entries.retain(|instant| now.duration_since(*instant) < window_duration);
        let current = entries.len() as i64;
        let limited = current >= limit;
        if !limited {
            entries.push(now);
        }
        RateLimitInfo {
            limited,
            limit,
            current_requests: current,
            reset_time: Utc::now().timestamp() + window,
            window,
        }
    }

    pub fn rate_limit_status(&self, identifier: &str) -> Value {
        let now = Instant::now();
        let mut limits = self.rate_limits.lock().expect("rate limit lock poisoned");
        let window = Duration::from_secs(self.settings.rate_limit_window.max(1) as u64);
        let entries = limits.entry(identifier.to_string()).or_default();
        entries.retain(|instant| now.duration_since(*instant) < window);
        json!({
            "status": "active",
            "current_requests": entries.len(),
            "burst_requests": entries.len(),
            "ttl": self.settings.rate_limit_window,
            "window_remaining": self.settings.rate_limit_window,
        })
    }

    pub fn reset_rate_limit(&self, identifier: &str) -> bool {
        self.rate_limits
            .lock()
            .expect("rate limit lock poisoned")
            .remove(identifier);
        true
    }

    pub async fn check_brute_force(&self, identifier: &str) -> Result<Option<Value>, ApiKeyError> {
        let spec = records::brute_force_table();
        let Some(row) = self
            .store
            .get(&spec, identifier)
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?
        else {
            return Ok(None);
        };
        let attempts = row
            .get("attempts")
            .and_then(Value::as_i64)
            .or_else(|| {
                row.get("attempts")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse().ok())
            })
            .unwrap_or(0);
        if attempts < self.settings.brute_force_max_attempts {
            return Ok(None);
        }
        let locked_until_raw = row
            .get("locked_until")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let Some(locked_until_raw) = locked_until_raw else {
            return Ok(None);
        };
        let Some(locked_until) = parse_timestamp(&locked_until_raw) else {
            return Ok(None);
        };
        let now = Utc::now().naive_utc();
        if locked_until <= now {
            let _ = self.clear_failed_attempts(identifier).await;
            return Ok(None);
        }
        let remaining = (locked_until - now).num_seconds().max(0);
        Ok(Some(json!({
            "locked_until": locked_until.and_utc().timestamp(),
            "remaining_time": remaining,
            "attempts": attempts,
        })))
    }

    pub async fn record_failed_attempt(&self, identifier: &str) -> Result<(), ApiKeyError> {
        let spec = records::brute_force_table();
        let existing = self
            .store
            .get(&spec, identifier)
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        let attempts = existing
            .as_ref()
            .and_then(|row| row.get("attempts"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
            + 1;
        let now = current_timestamp();
        let mut record = Map::new();
        record.insert("identifier".into(), Value::String(identifier.to_string()));
        record.insert("attempts".into(), Value::Number(attempts.into()));
        record.insert("last_attempt".into(), Value::String(now.clone()));
        record.insert("updated_at".into(), Value::String(now));
        if attempts >= self.settings.brute_force_max_attempts {
            let locked = Utc::now().naive_utc()
                + chrono::Duration::seconds(self.settings.brute_force_lockout_time);
            record.insert(
                "locked_until".into(),
                Value::String(locked.format("%Y-%m-%d %H:%M:%S").to_string()),
            );
        }
        self.store
            .upsert(&spec, &record)
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        self.failures
            .lock()
            .expect("failure lock poisoned")
            .insert(identifier.to_string(), (attempts, Utc::now().timestamp()));
        Ok(())
    }

    pub async fn clear_failed_attempts(&self, identifier: &str) -> Result<(), ApiKeyError> {
        self.store
            .delete(&records::brute_force_table(), identifier)
            .await
            .map_err(|error| ApiKeyError::Other(error.to_string()))?;
        self.failures
            .lock()
            .expect("failure lock poisoned")
            .remove(identifier);
        Ok(())
    }

    pub fn has_recent_session_expiration(&self, _identifier: &str) -> bool {
        false
    }

    pub fn record_session_expiration(&self, _identifier: &str) {}

    pub fn sanitize_input(&self, value: &str, max_length: usize) -> String {
        let value: String = value
            .chars()
            .take(max_length)
            .filter(|character| char::from_u32(*character as u32).is_some())
            .collect();
        value
            .replace("\r\n", "")
            .replace(['\r', '\n'], "")
            .chars()
            .filter(|character| *character as u32 >= 32 || *character == '\t')
            .collect::<String>()
            .trim()
            .to_string()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApiKeyError {
    #[error("{0}")]
    Other(String),
}

fn current_timestamp() -> String {
    Utc::now()
        .naive_utc()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

pub fn parse_timestamp(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    if let Ok(number) = value.parse::<i64>() {
        return chrono::DateTime::from_timestamp(number, 0).map(|date| date.naive_utc());
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Some(parsed);
        }
    }
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.naive_utc())
}

fn cookie_value(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    // HTTP/2 can split Cookie into multiple fields; check all of them.
    for value in headers.get_all(header::COOKIE) {
        let cookies = value.to_str().ok()?;
        for pair in cookies.split(';') {
            let pair = pair.trim();
            if let Some((key, value)) = pair.split_once('=') {
                if key.trim() == name {
                    return Some(value.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn validate_username(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 30
        && username.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
}

pub fn totp_from_secret(secret: &str, account_name: &str) -> Result<totp_rs::Totp, String> {
    let secret = totp_rs::Secret::try_from_base32(secret).map_err(|error| error.to_string())?;
    totp_rs::Builder::new()
        .with_secret(secret)
        .with_issuer(Some("WireGate"))
        .with_account_name(if account_name.is_empty() {
            "WireGate"
        } else {
            account_name
        })
        .build()
        .map_err(|error| error.to_string())
}

pub fn verify_totp(secret: &str, code: &str) -> bool {
    if code.len() != 6 || !code.chars().all(|character| character.is_ascii_digit()) {
        return false;
    }
    totp_from_secret(secret, "WireGate")
        .map(|totp| totp.check_current(code).unwrap_or(0) > 0)
        .unwrap_or(false)
}

pub fn totp_uri(secret: &str, username: &str) -> Result<String, String> {
    totp_from_secret(secret, username)?
        .to_url()
        .map_err(|error| error.to_string())
}

impl FromRequestParts<Arc<AppState>> for AuthUser {
    type Rejection = crate::error::ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        if let Some(header_value) = parts
            .headers
            .get(API_KEY_HEADER)
            .and_then(|value| value.to_str().ok())
        {
            if state.dashboard.get_bool("Server", "dashboard_api_key")
                && state.auth.verify_api_key(header_value).await
            {
                return Ok(Self {
                    username: "api_key".into(),
                    authenticated: true,
                    api_key: true,
                    session_id: None,
                    user_data: None,
                });
            }
        }

        if !state.dashboard.get_bool("Server", "auth_req") {
            return Ok(Self {
                username: state.dashboard.get_string("Account", "username"),
                authenticated: true,
                api_key: false,
                session_id: None,
                user_data: None,
            });
        }

        let session = parts
            .extensions
            .get::<SessionHandle>()
            .cloned()
            .ok_or_else(|| crate::error::ApiError::unauthorized("Authentication required"))?;
        let data = session
            .data()
            .ok_or_else(|| crate::error::ApiError::unauthorized("Authentication required"))?;
        if data.session_id.is_empty() || data.username.is_empty() || data.auth_token.is_empty() {
            return Err(crate::error::ApiError::unauthorized(
                "Authentication required",
            ));
        }
        let auth_cookie = cookie_value(&parts.headers, "authToken")
            .ok_or_else(|| crate::error::ApiError::unauthorized("Authentication required"))?;
        if !constant_time_equal(&auth_cookie, &data.auth_token) {
            return Err(crate::error::ApiError::unauthorized(
                "Authentication required",
            ));
        }
        if data.last_activity > 0.0
            && crate::session::now_seconds() - data.last_activity
                > state.settings.session_timeout() as f64
        {
            state.auth.record_session_expiration("session");
            return Err(crate::error::ApiError::unauthorized("Session expired"));
        }
        session.touch();
        Ok(Self {
            username: data.username,
            authenticated: true,
            api_key: false,
            session_id: Some(data.session_id),
            user_data: data.user_data,
        })
    }
}

/// Extract the session even for endpoints that only optionally require auth.
pub struct OptionalUser(pub Option<AuthUser>);

impl FromRequestParts<Arc<AppState>> for OptionalUser {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(AuthUser::from_request_parts(parts, state).await.ok()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_validation_matches_python() {
        assert!(validate_username("admin"));
        assert!(validate_username("john.doe-1"));
        assert!(!validate_username(""));
        assert!(!validate_username("bad user"));
        assert!(!validate_username("üser"));
    }

    #[test]
    fn timestamps_parse_variants() {
        assert!(parse_timestamp("2026-01-01 10:00:00").is_some());
        assert!(parse_timestamp("2026-01-01T10:00:00").is_some());
        assert!(parse_timestamp("1767261600").is_some());
    }
}
