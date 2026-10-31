// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! IPTables hook (PreUp/PostUp/PreDown/PostDown) routes.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::{json, Map, Value};
use wiregate_system::HookKind;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

fn field<'a>(config: &'a wiregate_domain::Configuration, kind: HookKind) -> &'a str {
    match kind {
        HookKind::PreUp => &config.pre_up,
        HookKind::PostUp => &config.post_up,
        HookKind::PreDown => &config.pre_down,
        HookKind::PostDown => &config.post_down,
    }
}

fn set_field(config: &mut wiregate_domain::Configuration, kind: HookKind, value: String) {
    match kind {
        HookKind::PreUp => config.pre_up = value,
        HookKind::PostUp => config.post_up = value,
        HookKind::PreDown => config.pre_down = value,
        HookKind::PostDown => config.post_down = value,
    }
}

fn script_paths(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for command in raw.split(';') {
        let command = command.trim();
        if command.ends_with(".sh") || command.ends_with(".bash") {
            paths.push(command.to_string());
            continue;
        }
        for part in command.split_whitespace() {
            if part.ends_with(".sh") || part.ends_with(".bash") {
                paths.push(part.to_string());
            }
        }
    }
    paths
}

async fn get_hook(state: &AppState, data: &Value, kind: HookKind) -> Json<ApiResponse<Value>> {
    let Some(name) = data
        .get("configurationName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let Some(config) = state.configuration(name) else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let paths = script_paths(field(&config, kind));
    if paths.is_empty() {
        return Json(fail(format!("No {} scripts found", kind.as_str())));
    }
    let mut contents = Map::new();
    for path in &paths {
        let content = tokio::fs::read_to_string(path)
            .await
            .unwrap_or_else(|error| format!("Error reading file: {error}"));
        contents.insert(path.clone(), Value::String(content));
    }
    Json(ok(json!({
        "paths": paths,
        "contents": contents,
        format!("raw_{}", kind.as_str().to_ascii_lowercase()): field(&config, kind),
    })))
}

async fn update_hook(
    state: &AppState,
    data: &Value,
    kind: HookKind,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(name) = data
        .get("configurationName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Ok(Json(fail("Please provide a valid configuration name")));
    };
    let Some(content) = data.get("content").and_then(Value::as_str) else {
        return Ok(Json(fail("Please provide script content")));
    };
    let Some(mut config) = state.configuration(name) else {
        return Ok(Json(fail("Please provide a valid configuration name")));
    };
    let paths = script_paths(field(&config, kind));
    if paths.is_empty() {
        let path = state
            .hooks
            .write(name, kind, content)
            .await
            .map_err(ApiError::internal)?;
        set_field(&mut config, kind, path.to_string_lossy().to_string());
        config
            .write()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        state.store_configuration(config);
        return Ok(Json(ApiResponse::ok_message(
            format!("{} script created successfully", kind.as_str()),
            json!({ "path": path }),
        )));
    }

    for path in paths {
        let target = PathBuf::from(&path);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        wiregate_system::hooks::ensure_valid_hook(content, &state.hooks.root)
            .map_err(ApiError::internal)?;
        tokio::fs::write(&target, content).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                tokio::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).await;
        }
    }
    Ok(Json(ApiResponse::ok_message(
        format!("{} script updated successfully", kind.as_str()),
        Value::Null,
    )))
}

macro_rules! hook_routes {
    ($get_name:ident, $update_name:ident, $kind:expr) => {
        pub async fn $get_name(
            _user: AuthUser,
            State(state): State<Arc<AppState>>,
            Json(data): Json<Value>,
        ) -> Json<ApiResponse<Value>> {
            get_hook(&state, &data, $kind).await
        }

        pub async fn $update_name(
            _user: AuthUser,
            State(state): State<Arc<AppState>>,
            Json(data): Json<Value>,
        ) -> Result<Json<ApiResponse<Value>>, ApiError> {
            update_hook(&state, &data, $kind).await
        }
    };
}

hook_routes!(
    get_config_tables_preup,
    update_config_tables_preup,
    HookKind::PreUp
);
hook_routes!(
    get_config_tables_postup,
    update_config_tables_postup,
    HookKind::PostUp
);
hook_routes!(
    get_config_tables_predown,
    update_config_tables_predown,
    HookKind::PreDown
);
hook_routes!(
    get_config_tables_postdown,
    update_config_tables_postdown,
    HookKind::PostDown
);
