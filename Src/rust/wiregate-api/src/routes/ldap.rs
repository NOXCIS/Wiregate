// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! LDAP settings and connection-test endpoints.
//! Ported from `routes/ldap_auth_api.py`.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use ldap3::{LdapConnAsync, Scope};
use serde_json::{Map, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

const SETTING_KEYS: [&str; 11] = [
    "enabled",
    "server",
    "port",
    "use_ssl",
    "domain",
    "bind_dn",
    "search_base",
    "search_filter",
    "attr_username",
    "require_group",
    "group_dn",
];

pub async fn get_ldap_settings(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut settings = Map::new();
    for key in SETTING_KEYS {
        settings.insert(
            key.to_string(),
            Value::String(state.dashboard.get_string("LDAP", key)),
        );
    }
    Json(ok(Value::Object(settings)))
}

fn value_to_setting(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub async fn save_ldap_settings(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(values) = payload.as_object() else {
        return Json(ApiResponse::fail("Invalid settings payload"));
    };
    for (key, value) in values {
        // Python's SaveLDAPSettings ignores individual SetConfig failures
        // (notably the generic "Field cannot be empty!" rejection for optional
        // LDAP fields such as bind_password / group_dn). Preserve that
        // behaviour so optional fields can be cleared without failing the
        // whole request.
        let _ = state
            .dashboard
            .set("LDAP", key, Value::String(value_to_setting(value)));
    }
    match state.dashboard.save() {
        Ok(()) => Json(ApiResponse::ok_message(
            "Settings saved successfully",
            Value::Null,
        )),
        Err(error) => Json(ApiResponse::fail(format!(
            "Failed to save settings: {error}"
        ))),
    }
}

fn payload_string(payload: &Map<String, Value>, key: &str) -> String {
    payload.get(key).map(value_to_setting).unwrap_or_default()
}

fn payload_bool(payload: &Map<String, Value>, key: &str) -> bool {
    match payload.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_i64().map(|value| value != 0).unwrap_or(false),
        Some(Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "yes" | "true" | "on"
        ),
        _ => false,
    }
}

pub async fn test_ldap_connection(
    _user: AuthUser,
    Json(payload): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(payload) = payload.as_object() else {
        return Err(ApiError::unprocessable("Invalid LDAP settings payload"));
    };
    let server = payload_string(payload, "server");
    if server.trim().is_empty() {
        return Err(ApiError::unprocessable("server is required"));
    }
    let port = payload_string(payload, "port");
    let port = if port.trim().is_empty() {
        "389".to_string()
    } else {
        port
    };
    let use_ssl = payload_bool(payload, "use_ssl");
    let bind_dn = payload_string(payload, "bind_dn");
    let bind_password = payload_string(payload, "bind_password");
    let search_base = payload_string(payload, "search_base");
    let url = format!(
        "{}://{}:{}",
        if use_ssl { "ldaps" } else { "ldap" },
        server,
        port
    );

    let test = async {
        let (connection, mut ldap) = LdapConnAsync::new(&url)
            .await
            .map_err(|error| format!("LDAP Error: {error}"))?;
        ldap3::drive!(connection);
        let bind = ldap
            .simple_bind(&bind_dn, &bind_password)
            .await
            .map_err(|error| format!("LDAP Error: {error}"))?;
        if bind.rc != 0 {
            let _ = ldap.unbind().await;
            return Err(format!("Bind failed: {}", bind.text));
        }
        let search = ldap
            .search(&search_base, Scope::Subtree, "(objectClass=*)", vec!["*"])
            .await
            .map_err(|error| format!("LDAP Error: {error}"))?;
        let (entries, result) = search
            .success()
            .map_err(|error| format!("Search failed: {error}"))?;
        let _ = ldap.unbind().await;
        if entries.is_empty() && result.rc != 0 {
            return Err(format!("Search failed: {}", result.text));
        }
        Ok::<(), String>(())
    }
    .await;

    match test {
        Ok(()) => Ok(Json(ApiResponse::ok_message(
            "Connection successful",
            Value::Null,
        ))),
        Err(message) => Ok(Json(ApiResponse::fail(message))),
    }
}
