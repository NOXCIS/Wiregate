// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Authentication and setup routes, ported from `routes/auth_api.py`.

use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};
use wiregate_types::ApiResponse;

use crate::auth::{validate_username, verify_totp, AuthUser, OptionalUser};
use crate::dashboard_config::{
    generate_base32_secret, validate_password_policy, verify_password, ConfigError,
};
use crate::error::ApiError;
use crate::ldap::authenticate_ldap;
use crate::rate_limit::ClientIp;
use crate::session::{constant_time_equal, generate_token, SessionData, SessionHandle};
use crate::state::AppState;

fn save_config(state: &AppState) -> Result<(), ApiError> {
    state
        .dashboard
        .save()
        .map_err(|error| ApiError::internal(error))
}

pub async fn handshake() -> Json<ApiResponse<Value>> {
    Json(ApiResponse::empty_ok())
}

pub async fn security_check(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let auth_required = state.dashboard.get_bool("Server", "auth_req");
    let password_hashed = state
        .dashboard
        .get_string("Account", "password")
        .starts_with("$2");
    let totp_enabled = state.dashboard.get_bool("Account", "enable_totp");
    let api_keys_enabled = state.dashboard.get_bool("Server", "dashboard_api_key");
    let checks = json!({
        "authentication_required": auth_required,
        "password_hashed": password_hashed,
        "totp_enabled": totp_enabled,
        "api_keys_enabled": api_keys_enabled,
        "session_secure": state.settings.secure_session,
        "https_cookies": state.settings.secure_session,
    });
    Json(ApiResponse::ok(checks))
}

pub async fn validate_authentication(
    OptionalUser(user): OptionalUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    if !state.dashboard.get_bool("Server", "auth_req") {
        return Json(ApiResponse::ok(Value::Bool(true)));
    }
    let authenticated = user
        .as_ref()
        .map(|user| user.authenticated)
        .unwrap_or(false);
    if authenticated {
        Json(ApiResponse::ok(Value::Bool(true)))
    } else {
        let mut response = ApiResponse::fail("Not authenticated");
        response.data = Some(Value::Bool(false));
        Json(response)
    }
}

pub async fn require_authentication(
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok(Value::Bool(
        state.dashboard.get_bool("Server", "auth_req"),
    )))
}

pub async fn authenticate(
    State(state): State<Arc<AppState>>,
    Extension(session): Extension<SessionHandle>,
    Extension(client): Extension<ClientIp>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if !state.dashboard.get_bool("Server", "auth_req") {
        let welcome = state
            .dashboard
            .get("Other", "welcome_session", true)
            .unwrap_or(Value::Bool(false));
        session.replace(Some(SessionData::new("anonymous")));
        return Ok(Json(ApiResponse::ok(welcome)));
    }

    let username = state.auth.sanitize_input(
        body.get("username").and_then(Value::as_str).unwrap_or(""),
        30,
    );
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !validate_username(&username) {
        return Ok(Json(ApiResponse::fail("Invalid username format")));
    }
    let ip = client.0.clone();
    if let Some(info) = state
        .auth
        .check_brute_force(&ip)
        .await
        .map_err(ApiError::internal)?
    {
        let remaining = info
            .get("remaining_time")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        return Err(ApiError::Http {
            status: axum::http::StatusCode::LOCKED,
            message: format!(
                "Account temporarily locked due to too many failed attempts. Try again in {remaining} seconds."
            ),
            data: Some(info),
        });
    }

    let ldap_enabled = state.dashboard.get_bool("LDAP", "enabled");
    if ldap_enabled {
        match authenticate_ldap(&state.dashboard, &username, &password).await {
            Ok(ldap_user) => {
                let mut data = SessionData::new(username);
                data.user_data = Some(ldap_user.to_json());
                session.replace(Some(data));
                state
                    .auth
                    .clear_failed_attempts(&ip)
                    .await
                    .map_err(ApiError::internal)?;
                let welcome = state
                    .dashboard
                    .get("Other", "welcome_session", true)
                    .unwrap_or(Value::Bool(false));
                return Ok(Json(ApiResponse::ok(welcome)));
            }
            Err(error) => {
                tracing::warn!(%error, username, "LDAP authentication failed");
                state
                    .auth
                    .record_failed_attempt(&ip)
                    .await
                    .map_err(ApiError::internal)?;
                return Ok(Json(ApiResponse::fail("Authentication failed")));
            }
        }
    }

    let stored_password = state.dashboard.get_string("Account", "password");
    if stored_password.is_empty() {
        return Ok(Json(ApiResponse::fail(
            "Authentication system error. Please contact administrator.",
        )));
    }
    let valid = verify_password(&password, &stored_password);
    if valid && !stored_password.starts_with("$2") {
        // Legacy plaintext password: upgrade on successful login.
        if let Err(error) = state.dashboard.set_account_password(&password) {
            tracing::error!(%error, "failed to hash legacy password");
        } else {
            let _ = state.dashboard.save();
        }
    }
    let totp_enabled = state.dashboard.get_bool("Account", "enable_totp");
    let totp_valid = if totp_enabled {
        let code = body.get("totp").and_then(Value::as_str).unwrap_or("");
        if code.is_empty() {
            return Ok(Json(ApiResponse::fail(
                "TOTP code is required when TOTP is enabled",
            )));
        }
        if code.len() != 6 || !code.chars().all(|character| character.is_ascii_digit()) {
            return Ok(Json(ApiResponse::fail("Invalid TOTP code format")));
        }
        verify_totp(&state.dashboard.get_string("Account", "totp_key"), code)
    } else {
        true
    };

    let configured_username = state.dashboard.get_string("Account", "username");
    if valid && username == configured_username && totp_valid {
        session.replace(Some(SessionData::new(username)));
        state
            .auth
            .clear_failed_attempts(&ip)
            .await
            .map_err(ApiError::internal)?;
        let welcome = state
            .dashboard
            .get("Other", "welcome_session", true)
            .unwrap_or(Value::Bool(false));
        return Ok(Json(ApiResponse::ok(welcome)));
    }

    if !valid {
        state
            .auth
            .record_failed_attempt(&ip)
            .await
            .map_err(ApiError::internal)?;
    }
    let message = if totp_enabled {
        "Sorry, your username, password or OTP is incorrect."
    } else {
        "Sorry, your username or password is incorrect."
    };
    Ok(Json(ApiResponse::fail(message)))
}

pub async fn signout(Extension(session): Extension<SessionHandle>) -> Response {
    session.replace(None);
    let mut response = Json(ApiResponse::ok_message(
        "Logged out successfully",
        Value::Null,
    ));
    response.0.status = true;
    response.into_response()
}

use axum::response::Response;

pub async fn csrf_token(Extension(session): Extension<SessionHandle>) -> Json<ApiResponse<Value>> {
    let token = match session.csrf_token() {
        Some(token) => token,
        None => {
            let token = generate_token(32);
            session.update(|data| data.csrf_token = token.clone());
            token
        }
    };
    Json(ApiResponse::ok(json!({ "csrf_token": token })))
}

pub async fn is_totp_enabled(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    let enabled = state.dashboard.get_bool("Account", "enable_totp")
        && state.dashboard.get_bool("Account", "totp_verified");
    Json(ApiResponse::ok(Value::Bool(enabled)))
}

pub async fn welcome_totp_link(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    if !state.dashboard.get_bool("Other", "welcome_session") {
        return Json(ApiResponse::fail("Setup already completed"));
    }
    if state.dashboard.get_bool("Account", "totp_verified") {
        return Json(ApiResponse::empty_ok());
    }
    let pending = state.dashboard.get_string("Account", "totp_pending_key");
    let key = if pending.is_empty() {
        let key = generate_base32_secret();
        if let Err(error) = state.dashboard.set_totp("totp_pending_key", &key) {
            return Json(ApiResponse::fail(error.to_string()));
        }
        let _ = save_config(&state);
        key
    } else {
        pending
    };
    match crate::auth::totp_uri(&key, &state.dashboard.get_string("Account", "username")) {
        Ok(uri) => Json(ApiResponse::ok(Value::String(uri))),
        Err(error) => Json(ApiResponse::fail(error)),
    }
}

pub async fn welcome_verify_totp(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    if !state.dashboard.get_bool("Other", "welcome_session") {
        return Json(ApiResponse::fail("Setup already completed"));
    }
    let pending = state.dashboard.get_string("Account", "totp_pending_key");
    if pending.is_empty() {
        return Json(ApiResponse::fail("No pending TOTP setup found"));
    }
    let code = body.get("totp").and_then(Value::as_str).unwrap_or("");
    let valid = verify_totp(&pending, code);
    if valid {
        let _ = state.dashboard.set_totp("totp_key", &pending);
        let _ = state.dashboard.set_totp("totp_pending_key", "");
        let _ = state.dashboard.set_totp("totp_verified", "true");
        let _ = state.dashboard.set_totp("enable_totp", "true");
        let _ = save_config(&state);
    }
    Json(ApiResponse::ok(Value::Bool(valid)))
}

pub async fn reset_mfa(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    if !state.dashboard.get_bool("Other", "welcome_session") {
        return Json(ApiResponse::fail("Setup already completed"));
    }
    let _ = state.dashboard.set_totp("totp_pending_key", "");
    let _ = state.dashboard.set_totp("totp_verified", "false");
    let _ = state.dashboard.set_totp("enable_totp", "false");
    let _ = save_config(&state);
    Json(ApiResponse::ok(Value::Bool(true)))
}

pub async fn welcome_finish(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    if !state.dashboard.get_bool("Other", "welcome_session") {
        return Json(ApiResponse::empty_ok());
    }
    let new_password = body
        .get("newPassword")
        .and_then(Value::as_str)
        .unwrap_or("");
    let repeat = body
        .get("repeatNewPassword")
        .and_then(Value::as_str)
        .unwrap_or("");
    if new_password != repeat {
        return Json(ApiResponse::fail("Passwords do not match"));
    }
    if let Err(error) = validate_password_policy(new_password) {
        return Json(ApiResponse::fail(error));
    }
    let username = body
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if username.is_empty() {
        return Json(ApiResponse::fail("Username cannot be empty"));
    }
    if let Err(error) =
        state
            .dashboard
            .set("Account", "username", Value::String(username.to_string()))
    {
        return Json(ApiResponse::fail(error.to_string()));
    }
    if let Err(error) = state.dashboard.set_account_password(new_password) {
        return Json(ApiResponse::fail(error.to_string()));
    }
    if let Err(error) = state
        .dashboard
        .set("Other", "welcome_session", Value::Bool(false))
    {
        return Json(ApiResponse::fail(error.to_string()));
    }
    if let Err(error) = save_config(&state) {
        return Json(ApiResponse::fail(error.to_string()));
    }
    Json(ApiResponse::ok(Value::Bool(true)))
}

pub async fn rate_limit_status(
    State(state): State<Arc<AppState>>,
    Extension(client): Extension<ClientIp>,
) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok(state.auth.rate_limit_status(&client.0)))
}

pub async fn reset_rate_limit(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let identifier = body.get("identifier").and_then(Value::as_str).unwrap_or("");
    if state.auth.reset_rate_limit(identifier) {
        Json(ApiResponse::ok_message(
            format!("Rate limit reset for {identifier}"),
            Value::Null,
        ))
    } else {
        Json(ApiResponse::fail("Failed to reset rate limit"))
    }
}

pub async fn validate_csrf(
    Extension(session): Extension<SessionHandle>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let provided = body.get("csrf_token").and_then(Value::as_str).unwrap_or("");
    match session.csrf_token() {
        None => Json(ApiResponse::fail("No CSRF token in session")),
        Some(expected) if constant_time_equal(provided, &expected) => {
            Json(ApiResponse::ok_message("CSRF token is valid", Value::Null))
        }
        Some(_) => Json(ApiResponse::fail("Invalid CSRF token")),
    }
}

pub async fn distributed_rate_limit_test(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Extension(client): Extension<ClientIp>,
) -> Json<ApiResponse<Value>> {
    let ip = client.0.clone();
    let info = state.auth.hit_rate_limit(&ip, 10, 60);
    Json(ApiResponse::ok(json!({
        "is_limited": info.limited,
        "info": {
            "current_requests": info.current_requests,
            "limit": info.limit,
            "window": info.window,
            "reset_time": info.reset_time,
        },
        "identifier": ip,
    })))
}

pub async fn rate_limit_metrics(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok(json!({
        "enabled": true,
        "total_requests": 0,
        "limited_requests": 0,
        "unique_identifiers": 0,
        "window_seconds": 3600,
    })))
}

pub async fn rate_limit_health(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok(json!({
        "status": "healthy",
        "backend": "memory",
        "timestamp": chrono::Utc::now().to_rfc3339(),
    })))
}

pub async fn top_limited_identifiers(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok(Value::Array(Vec::new())))
}

pub async fn cleanup_rate_limit_metrics(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::ok_message(
        "Cleaned up 0 old metrics entries",
        Value::Null,
    ))
}

impl From<ConfigError> for ApiError {
    fn from(error: ConfigError) -> Self {
        ApiError::bad_request(error.to_string())
    }
}
