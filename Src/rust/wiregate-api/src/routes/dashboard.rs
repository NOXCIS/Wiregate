// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Dashboard configuration and API-key routes, ported from `routes/core/dashboard.py`.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::dashboard_config::validate_password_policy;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

fn reload_if(config: &crate::dashboard_config::DashboardConfig, section: &str, key: &str) -> bool {
    section == "Server" && key.eq_ignore_ascii_case("wg_conf_path") && config.path().exists()
}

pub async fn get_dashboard_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    Json(ok(Value::Object(state.dashboard.to_json())))
}

pub async fn update_dashboard_configuration_item(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let section = data
        .get("section")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let key = data
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let value = data.get("value").cloned().unwrap_or(Value::Null);
    if section.is_empty() || key.is_empty() {
        return Ok(Json(fail("Please provide section and key")));
    }
    if section.eq_ignore_ascii_case("Account") && key.eq_ignore_ascii_case("password") {
        let Some(object) = value.as_object() else {
            return Ok(Json(fail("Password change requires an object")));
        };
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
        if !crate::dashboard_config::verify_password(
            current,
            &state.dashboard.get_string("Account", "password"),
        ) {
            return Ok(Json(fail("Current password does not match.")));
        }
        if new != repeat {
            return Ok(Json(fail("New passwords do not match")));
        }
        if let Err(error) = validate_password_policy(new) {
            return Ok(Json(fail(error)));
        }
        state
            .dashboard
            .set_account_password(new)
            .map_err(ApiError::internal)?;
        state.dashboard.save().map_err(ApiError::internal)?;
        return Ok(Json(ok(Value::String(new.to_string()))));
    }

    if let Err(error) = state.dashboard.set(&section, &key, value.clone()) {
        return Ok(Json(fail(error.to_string())));
    }
    state.dashboard.save().map_err(ApiError::internal)?;
    if reload_if(&state.dashboard, &section, &key) {
        state.reload_configurations().await;
    }
    let value = state
        .dashboard
        .get(&section, &key, true)
        .unwrap_or(Value::Null);
    Ok(Json(ok(value)))
}

fn api_keys_enabled(state: &AppState) -> bool {
    state.dashboard.get_bool("Server", "dashboard_api_key")
}

pub async fn get_dashboard_api_keys(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if !api_keys_enabled(&state) {
        return Ok(Json(fail("WGDashboard API Keys function is disabled")));
    }
    let keys = state.auth.refresh_api_keys().await?;
    Ok(Json(ok(Value::Array(
        keys.iter().map(|key| key.to_json()).collect(),
    ))))
}

pub async fn new_dashboard_api_key(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if !api_keys_enabled(&state) {
        return Ok(Json(fail("Dashboard API Keys function is disabled")));
    }
    let never_expire = data
        .get("neverExpire")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let expired_at = if never_expire {
        None
    } else {
        let raw = data
            .get("ExpiredAt")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if raw.is_empty() {
            return Ok(Json(fail("Please provide ExpiredAt")));
        }
        Some(raw.to_string())
    };
    let new_key = state
        .auth
        .create_api_key(expired_at)
        .await
        .map_err(|error| ApiError::internal(error))?;
    let prefix = new_key.chars().take(8).collect::<String>();
    let keys = state.auth.refresh_api_keys().await?;
    let mut payload = Vec::new();
    for key in keys {
        let mut json = key.to_json();
        if key.key_id == prefix {
            json["_isNew"] = Value::Bool(true);
            json["Key"] = Value::String(new_key.clone());
        }
        payload.push(json);
    }
    let mut response = ApiResponse::ok(Value::Array(payload));
    response.message = Some(new_key);
    Ok(Json(response))
}

pub async fn delete_dashboard_api_key(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if !api_keys_enabled(&state) {
        return Ok(Json(fail("Dashboard API Keys function is disabled")));
    }
    let Some(raw) = data
        .get("Key")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Ok(Json(fail("API key identifier is required")));
    };
    let prefix = raw.chars().take(8).collect::<String>();
    let keys = state.auth.refresh_api_keys().await?;
    let Some(key) = keys
        .into_iter()
        .find(|key| key.key_id == prefix || key.key_id.starts_with(&prefix))
    else {
        return Ok(Json(fail("API key not found")));
    };
    state
        .auth
        .delete_api_key(&key.key_id)
        .await
        .map_err(ApiError::internal)?;
    let keys = state.auth.refresh_api_keys().await?;
    Ok(Json(ok(Value::Array(
        keys.iter().map(|key| key.to_json()).collect(),
    ))))
}

pub async fn get_dashboard_theme(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    Json(ok(state
        .dashboard
        .get("Server", "dashboard_theme", true)
        .unwrap_or(Value::Null)))
}

pub async fn get_dashboard_version(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    Json(ok(state
        .dashboard
        .get("Server", "version", true)
        .unwrap_or(Value::Null)))
}

pub async fn get_dashboard_proto(State(state): State<Arc<AppState>>) -> Json<ApiResponse<Value>> {
    Json(ok(state
        .dashboard
        .get("Server", "protocol", true)
        .unwrap_or(Value::Null)))
}

#[allow(dead_code)]
fn _json_unused() -> Value {
    json!({})
}
