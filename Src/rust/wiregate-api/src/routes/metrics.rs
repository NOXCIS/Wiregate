// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! System, task, and database metrics, ported from `routes/metrics_api.py`.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct MetricsQuery {
    #[serde(default = "default_window")]
    pub time_window: u64,
    pub task_name: Option<String>,
    pub table_name: Option<String>,
}

fn default_window() -> u64 {
    3600
}

fn clamp_window(value: u64) -> u64 {
    value.clamp(60, 86_400)
}

fn sample_host(state: &AppState) {
    if let Ok(mut collector) = state.metrics.lock() {
        let snapshot = collector.snapshot();
        let disk_percent = snapshot
            .disk
            .values()
            .map(|disk| disk.percent)
            .fold(0.0f64, f64::max);
        state.telemetry.record_system(
            snapshot.cpu.cpu_percent as f64,
            snapshot.memory.virtual_memory.percent,
        );
        let _ = disk_percent;
    }
}

pub async fn get_metrics(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<MetricsQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let window = clamp_window(query.time_window);
    sample_host(&state);
    let tasks = state
        .telemetry
        .task_summary(query.task_name.as_deref(), window);
    let database = state
        .telemetry
        .db_summary(query.table_name.as_deref(), window);
    let system = state.telemetry.system_summary(window);
    let mut data = serde_json::Map::new();
    if !tasks.is_empty() {
        data.insert("tasks".into(), serde_json::to_value(tasks)?);
    }
    if !database.is_empty() {
        data.insert("database".into(), serde_json::to_value(database)?);
    }
    if let Some(system) = system {
        data.insert("system".into(), serde_json::to_value(system)?);
    }
    data.insert("time_window_seconds".into(), json!(window));
    Ok(Json(ok(Value::Object(data))))
}

pub async fn get_task_metrics(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<MetricsQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let window = clamp_window(query.time_window);
    let tasks = state
        .telemetry
        .task_summary(query.task_name.as_deref(), window);
    Ok(Json(ok(json!({
        "tasks": tasks,
        "time_window_seconds": window,
    }))))
}

pub async fn get_database_metrics(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<MetricsQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let window = clamp_window(query.time_window);
    let database = state
        .telemetry
        .db_summary(query.table_name.as_deref(), window);
    Ok(Json(ok(json!({
        "database": database,
        "time_window_seconds": window,
    }))))
}

pub async fn cleanup_metrics(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let cleaned = state.telemetry.cleanup();
    Ok(Json(crate::error::ok_message(
        format!("Cleaned up {cleaned} old metric entries"),
        json!({ "cleaned_count": cleaned }),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_is_bounded() {
        assert_eq!(clamp_window(1), 60);
        assert_eq!(clamp_window(120), 120);
        assert_eq!(clamp_window(999_999), 86_400);
    }
}
