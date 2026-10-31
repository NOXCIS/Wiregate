// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Real-time per-configuration traffic, ported from `routes/data_charts_api.py`.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct TrafficQuery {
    #[serde(rename = "configurationName")]
    pub configuration_name: String,
}

pub async fn get_configuration_realtime_traffic(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<TrafficQuery>,
) -> Result<Json<ApiResponse<serde_json::Value>>, ApiError> {
    let Some(config) = state.configuration(&query.configuration_name) else {
        return Ok(Json(crate::error::fail("Configuration does not exist")));
    };
    if !config.status {
        return Ok(Json(ok(json!({ "sent": 0, "recv": 0 }))));
    }
    let mut monitor = state.traffic_monitor.lock().await;
    let snapshot = monitor
        .sample(&state.wg, &query.configuration_name, config.protocol())
        .await;
    Ok(Json(ok(json!({
        "sent": snapshot.sent,
        "recv": snapshot.recv,
    }))))
}
