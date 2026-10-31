// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Dashboard language selection, ported from `routes/locale_api.py`.
//!
//! English is the built-in locale and reports `null` to match the client contract.
//! Other languages are JSON dictionaries under `static/locale`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::{Map, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

fn locale_dir() -> Option<PathBuf> {
    let explicit = std::env::var("WIREGATE_STATIC_PATH").ok();
    let mut candidates = Vec::new();
    if let Some(explicit) = explicit {
        candidates.push(PathBuf::from(explicit).join("locale"));
    }
    candidates.extend([
        PathBuf::from("./static/locale"),
        PathBuf::from("Src/static/locale"),
        PathBuf::from("/WireGate/static/locale"),
        PathBuf::from("/app/static/locale"),
    ]);
    candidates.into_iter().find(|path| path.is_dir())
}

fn read_locale(language: &str) -> Option<Value> {
    if language.is_empty() || language == "en" || language.contains('/') || language.contains('\\')
    {
        return None;
    }
    let path = locale_dir()?.join(format!("{language}.json"));
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn available_languages() -> Value {
    if let Some(directory) = locale_dir() {
        let path = directory.join("active_languages.json");
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                return value;
            }
        }
    }
    Value::Object(Map::new())
}

pub async fn get_locale(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let language = state.dashboard.get_string("Server", "dashboard_language");
    Ok(Json(ok(read_locale(&language).unwrap_or(Value::Null))))
}

pub async fn get_available_languages() -> Json<ApiResponse<Value>> {
    Json(ok(available_languages()))
}

pub async fn update_locale(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let language = body
        .get("lang_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if language.is_empty() {
        return Ok(Json(crate::error::fail("Please specify a lang_id")));
    }
    let effective = if read_locale(language).is_some() {
        language
    } else {
        "en"
    };
    state.dashboard.set(
        "Server",
        "dashboard_language",
        Value::String(effective.to_string()),
    )?;
    state.dashboard.save()?;
    Ok(Json(ok(read_locale(effective).unwrap_or(Value::Null))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_has_no_dictionary() {
        assert!(read_locale("en").is_none());
        assert!(read_locale("../secret").is_none());
    }

    #[test]
    fn active_languages_is_an_object() {
        assert!(available_languages().is_object());
    }
}
