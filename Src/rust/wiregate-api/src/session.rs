// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Encrypted cookie sessions compatible with the WireGate session shape.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{AeadCore, Aes256Gcm, Key, Nonce};
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::settings::Settings;
use crate::state::AppState;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionData {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_token: String,
    #[serde(default)]
    pub csrf_token: String,
    #[serde(default)]
    pub user_data: Option<Value>,
    #[serde(default)]
    pub last_activity: f64,
    #[serde(default)]
    pub new_session: bool,
}

impl SessionData {
    pub fn new(username: impl Into<String>) -> Self {
        Self {
            session_id: generate_token(32),
            username: username.into(),
            auth_token: generate_token(32),
            csrf_token: generate_token(32),
            user_data: None,
            last_activity: now_seconds(),
            new_session: true,
        }
    }
}

#[derive(Debug)]
struct SessionInner {
    current: Option<SessionData>,
    original: Option<SessionData>,
    secure_cookie: bool,
    _auth_cookie: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionHandle {
    inner: Arc<Mutex<SessionInner>>,
}

impl SessionHandle {
    pub fn data(&self) -> Option<SessionData> {
        self.inner
            .lock()
            .expect("session lock poisoned")
            .current
            .clone()
    }

    pub fn replace(&self, value: Option<SessionData>) {
        self.inner.lock().expect("session lock poisoned").current = value;
    }

    pub fn update(&self, update: impl FnOnce(&mut SessionData)) {
        let mut inner = self.inner.lock().expect("session lock poisoned");
        if let Some(data) = inner.current.as_mut() {
            update(data);
        }
    }

    pub fn csrf_token(&self) -> Option<String> {
        self.inner
            .lock()
            .expect("session lock poisoned")
            .current
            .as_ref()
            .map(|data| data.csrf_token.clone())
            .filter(|token| !token.is_empty())
    }

    pub fn auth_token(&self) -> Option<String> {
        self.inner
            .lock()
            .expect("session lock poisoned")
            .current
            .as_ref()
            .map(|data| data.auth_token.clone())
    }

    pub fn is_authenticated(&self) -> bool {
        self.inner
            .lock()
            .expect("session lock poisoned")
            .current
            .as_ref()
            .map(|data| !data.session_id.is_empty() && !data.username.is_empty())
            .unwrap_or(false)
    }

    pub fn touch(&self) {
        self.update(|data| data.last_activity = now_seconds());
    }

    pub fn secure_cookie(&self) -> bool {
        self.inner
            .lock()
            .expect("session lock poisoned")
            .secure_cookie
    }
}

pub fn generate_token(length: usize) -> String {
    let mut bytes = vec![0u8; length];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn constant_time_equal(left: &str, right: &str) -> bool {
    use subtle::ConstantTimeEq;
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

pub struct SessionCipher {
    cipher: Aes256Gcm,
    timeout: i64,
}

impl SessionCipher {
    pub fn new(secret: &str, timeout: i64) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(secret.as_bytes());
        let key = hasher.finalize();
        Self {
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
            timeout,
        }
    }

    pub fn encrypt(&self, session: &SessionData) -> Option<String> {
        let payload = serde_json::to_vec(session).ok()?;
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self.cipher.encrypt(&nonce, payload.as_ref()).ok()?;
        let mut combined = Vec::with_capacity(12 + ciphertext.len());
        combined.extend_from_slice(nonce.as_slice());
        combined.extend_from_slice(&ciphertext);
        Some(URL_SAFE_NO_PAD.encode(combined))
    }

    pub fn decrypt(&self, value: &str) -> Option<SessionData> {
        let combined = URL_SAFE_NO_PAD.decode(value).ok()?;
        if combined.len() <= 12 {
            return None;
        }
        let (nonce_bytes, ciphertext) = combined.split_at(12);
        let plaintext = self
            .cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
            .ok()?;
        serde_json::from_slice(&plaintext).ok()
    }

    pub fn timeout(&self) -> i64 {
        self.timeout
    }
}

pub fn load_or_create_secret(settings: &Settings) -> String {
    if let Ok(secret) = std::env::var("SESSION_SECRET_KEY") {
        let secret = secret.trim();
        if !secret.is_empty() {
            return secret.to_string();
        }
    }
    let path = settings.db_path.join(".session_secret");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let existing = existing.trim();
        if !existing.is_empty() {
            return existing.to_string();
        }
    }
    let secret = generate_token(64);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if write_secret(&path, &secret).is_err() {
        tracing::warn!(
            path = %path.display(),
            "could not persist session secret; sessions will not survive restart"
        );
    }
    secret
}

fn write_secret(path: &Path, secret: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            file.write_all(secret.as_bytes())?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _existing = std::fs::read_to_string(path)?;
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn cookie_value(cookies: &str, name: &str) -> Option<String> {
    for pair in cookies.split(';') {
        let pair = pair.trim();
        if let Some((key, value)) = pair.split_once('=') {
            if key.trim() == name {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// HTTP/2 permits a Cookie header to be split across multiple fields. Axum's
/// `HeaderMap::get` only returns the first one, so join every field before
/// parsing names. Without this, a browser can send `session` in one field and
/// `authToken`/`sessionId` in another, making every authenticated request 401.
fn cookie_headers(headers: &axum::http::HeaderMap) -> String {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>()
        .join("; ")
}

fn request_is_secure(request: &Request) -> bool {
    if request.uri().scheme_str() == Some("https") {
        return true;
    }
    request
        .headers()
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("https")
        })
        .unwrap_or(false)
}

fn is_safari(request: &Request) -> bool {
    request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|agent| {
            let lower = agent.to_ascii_lowercase();
            lower.contains("safari") && lower.contains("webkit") && !lower.contains("chrome")
        })
        .unwrap_or(false)
}

pub fn cookie_header(name: &str, value: &str, max_age: i64, secure: bool) -> HeaderValue {
    let mut cookie = format!("{name}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("cookie header is valid")
}

pub fn delete_cookie_header(name: &str, secure: bool) -> HeaderValue {
    cookie_header(name, "", 0, secure)
}

/// Session middleware. Loads the encrypted `session` cookie and writes it back
/// when a handler changed session state.
pub async fn session_middleware(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let cookies = cookie_headers(request.headers());
    let session_cookie = cookie_value(&cookies, "session");
    let auth_cookie = cookie_value(&cookies, "authToken");
    let loaded = session_cookie
        .as_deref()
        .and_then(|value| state.sessions.decrypt(value));
    tracing::debug!(
        cookie_fields = request.headers().get_all(header::COOKIE).iter().count(),
        cookie_bytes = cookies.len(),
        has_session = session_cookie.is_some(),
        has_auth_token = auth_cookie.is_some(),
        session_loaded = loaded.is_some(),
        "loaded session cookies"
    );
    let secure = request_is_secure(&request) && !is_safari(&request);
    let handle = SessionHandle {
        inner: Arc::new(Mutex::new(SessionInner {
            current: loaded.clone(),
            original: loaded,
            secure_cookie: secure,
            _auth_cookie: auth_cookie,
        })),
    };
    request.extensions_mut().insert(handle.clone());

    let mut response = next.run(request).await;
    let (changed, current, new_session) = {
        let inner = handle.inner.lock().expect("session lock poisoned");
        (
            inner.current != inner.original,
            inner.current.clone(),
            inner
                .current
                .as_ref()
                .map(|data| data.new_session)
                .unwrap_or(false),
        )
    };
    if changed {
        match current {
            Some(session) => {
                if let Some(encrypted) = state.sessions.encrypt(&session) {
                    response.headers_mut().append(
                        header::SET_COOKIE,
                        cookie_header("session", &encrypted, state.sessions.timeout(), secure),
                    );
                }
                if new_session || !session.auth_token.is_empty() {
                    response.headers_mut().append(
                        header::SET_COOKIE,
                        cookie_header(
                            "authToken",
                            &session.auth_token,
                            state.sessions.timeout(),
                            secure,
                        ),
                    );
                    response.headers_mut().append(
                        header::SET_COOKIE,
                        cookie_header(
                            "sessionId",
                            &session.session_id,
                            state.sessions.timeout(),
                            secure,
                        ),
                    );
                }
                handle.update(|data| data.new_session = false);
            }
            None => {
                response
                    .headers_mut()
                    .append(header::SET_COOKIE, delete_cookie_header("session", secure));
                response.headers_mut().append(
                    header::SET_COOKIE,
                    delete_cookie_header("authToken", secure),
                );
                response.headers_mut().append(
                    header::SET_COOKIE,
                    delete_cookie_header("sessionId", secure),
                );
            }
        }
    }
    response
}

/// CSRF protection for state-changing API requests with an authenticated session.
pub async fn csrf_middleware(
    State(_state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let state_changing = matches!(
        method,
        axum::http::Method::POST
            | axum::http::Method::PUT
            | axum::http::Method::PATCH
            | axum::http::Method::DELETE
    );
    let exempt = ["/api/authenticate", "/api/validate-csrf", "/api/handshake"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || path.ends_with("/authenticate")
        || path.ends_with("/validate-csrf");
    if state_changing && !exempt {
        if let Some(session) = request.extensions().get::<SessionHandle>().cloned() {
            if session.is_authenticated() {
                let token = request
                    .headers()
                    .get("x-csrf-token")
                    .and_then(|value| value.to_str().ok());
                match (token, session.csrf_token()) {
                    (Some(token), Some(expected)) => {
                        if !constant_time_equal(token, &expected) {
                            return crate::error::ApiError::forbidden("Invalid CSRF token")
                                .into_response();
                        }
                    }
                    (None, Some(_)) => {
                        return crate::error::ApiError::forbidden(
                            "CSRF token required for authenticated requests",
                        )
                        .into_response();
                    }
                    (Some(token), None) => {
                        let generated = generate_token(32);
                        session.update(|data| data.csrf_token = generated.clone());
                        if !constant_time_equal(token, &generated) {
                            return crate::error::ApiError::forbidden("Invalid CSRF token")
                                .into_response();
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }
    next.run(request).await
}

/// Security headers matching the Python middleware.
pub async fn security_headers_middleware(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    if matches!(
        method,
        axum::http::Method::TRACE | axum::http::Method::CONNECT
    ) {
        return crate::error::ApiError::Http {
            status: axum::http::StatusCode::METHOD_NOT_ALLOWED,
            message: format!("Method {method} not allowed"),
            data: None,
        }
        .into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "referrer-policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static(
            "accelerometer=(), autoplay=(), camera=(), geolocation=(), microphone=(), usb=()",
        ),
    );
    response
}

pub fn random_api_key() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn api_key_prefix(key: &str) -> String {
    key.chars().take(8).collect()
}

pub fn path_join_safe(base: &Path, candidate: &str) -> Option<PathBuf> {
    if candidate.is_empty()
        || candidate.contains("..")
        || candidate.contains('/')
        || candidate.contains('\\')
    {
        return None;
    }
    let path = base.join(candidate);
    let resolved = path.canonicalize().ok()?;
    let base = base.canonicalize().ok()?;
    resolved.starts_with(base).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_cipher_round_trip() {
        let cipher = SessionCipher::new("test secret", 3600);
        let session = SessionData::new("admin");
        let encrypted = cipher.encrypt(&session).unwrap();
        assert_eq!(cipher.decrypt(&encrypted).unwrap(), session);
        assert!(cipher.decrypt("not-a-session").is_none());
    }

    /// Regression: serde_json's default number parser is not correctly
    /// rounded, so this timestamp decoded one ULP low and made
    /// `session_cipher_round_trip` intermittently fail. Keep the
    /// `float_roundtrip` feature enabled or this test will catch it.
    #[test]
    fn session_timestamp_json_round_trip_is_bit_exact() {
        let value: f64 = 1_793_439_388.859_794_1;
        let encoded = serde_json::to_string(&value).unwrap();
        let decoded: f64 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            value.to_bits(),
            decoded.to_bits(),
            "encoded={encoded} decoded={decoded:?}"
        );
    }

    #[test]
    fn cookie_parser_handles_multiple_values() {
        let cookies = "session=abc; authToken=def; theme=dark";
        assert_eq!(cookie_value(cookies, "session").as_deref(), Some("abc"));
        assert_eq!(cookie_value(cookies, "authToken").as_deref(), Some("def"));
        assert_eq!(cookie_value(cookies, "theme").as_deref(), Some("dark"));
        assert_eq!(cookie_value(cookies, "missing"), None);
    }

    #[test]
    fn token_has_url_safe_shape() {
        let token = generate_token(32);
        assert!(token.len() >= 40);
        assert!(!token.contains('='));
    }
}
