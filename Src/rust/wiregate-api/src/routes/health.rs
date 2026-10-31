// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Public health check, ported from `routes/health_api.py`.
//!
//! Returns the Python `HealthCheckResponse` shape (not the usual
//! `ApiResponse` envelope): `status`, `uptime_seconds`, `checks`, `timestamp`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::state::AppState;

async fn check_database(state: &AppState) -> Value {
    let started = std::time::Instant::now();
    match state.store.ping().await {
        Ok(()) => json!({
            "status": "healthy",
            "response_time_ms": round2(started.elapsed().as_secs_f64() * 1000.0),
            "message": format!(
                "{} database is accessible",
                if state.settings.dashboard_type.eq_ignore_ascii_case("scale") {
                    "PostgreSQL"
                } else {
                    "SQLite"
                }
            ),
        }),
        Err(error) => json!({
            "status": "unhealthy",
            "response_time_ms": round2(started.elapsed().as_secs_f64() * 1000.0),
            "message": format!("Database connection error: {error}"),
        }),
    }
}

async fn check_redis(state: &AppState) -> Value {
    if !state.settings.dashboard_type.eq_ignore_ascii_case("scale") {
        return json!({
            "status": "not_applicable",
            "response_time_ms": 0,
            "message": "Redis not used in simple mode",
        });
    }
    let started = std::time::Instant::now();
    let url = if state.settings.redis_password.is_empty() {
        format!(
            "redis://{}:{}/{}",
            state.settings.redis_host, state.settings.redis_port, state.settings.redis_db
        )
    } else {
        format!(
            "redis://:{}@{}:{}/{}",
            state.settings.redis_password,
            state.settings.redis_host,
            state.settings.redis_port,
            state.settings.redis_db
        )
    };
    let result = match redis::Client::open(url) {
        Ok(client) => match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.get_multiplexed_async_connection(),
        )
        .await
        {
            Ok(Ok(mut connection)) => {
                let pong: redis::RedisResult<String> =
                    redis::cmd("PING").query_async(&mut connection).await;
                pong.is_ok()
            }
            _ => false,
        },
        Err(_) => false,
    };
    if result {
        json!({
            "status": "healthy",
            "response_time_ms": round2(started.elapsed().as_secs_f64() * 1000.0),
            "message": "Redis is accessible",
        })
    } else {
        json!({
            "status": "unhealthy",
            "response_time_ms": round2(started.elapsed().as_secs_f64() * 1000.0),
            "message": "Redis connection error",
        })
    }
}

fn check_background_tasks(state: &AppState) -> Value {
    let tasks = state
        .background_tasks
        .read()
        .map(|tasks| tasks.clone())
        .unwrap_or_default();
    if tasks.is_empty() {
        return json!({
            "status": "degraded",
            "response_time_ms": 0,
            "message": "Background task status not available",
            "tasks": {},
        });
    }
    let mut failed = Vec::new();
    for (name, task) in &tasks {
        let running = task
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let crashed = task
            .get("crashed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !running || crashed {
            failed.push(name.clone());
        }
    }
    if failed.is_empty() {
        json!({
            "status": "healthy",
            "response_time_ms": 0,
            "message": "All background tasks are running",
            "tasks": tasks,
        })
    } else {
        json!({
            "status": "degraded",
            "response_time_ms": 0,
            "message": format!("Some background tasks are not running: {}", failed.join(", ")),
            "tasks": tasks,
        })
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub async fn health_check(State(state): State<Arc<AppState>>) -> Response {
    let (database, redis_check, background) =
        tokio::join!(check_database(&state), check_redis(&state), async {
            check_background_tasks(&state)
        });
    let scale = state.settings.dashboard_type.eq_ignore_ascii_case("scale");
    let mut statuses = vec![
        database
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unhealthy"),
        background
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unhealthy"),
    ];
    if scale {
        statuses.push(
            redis_check
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unhealthy"),
        );
    }
    let overall = if statuses.contains(&"unhealthy") {
        "unhealthy"
    } else if statuses.contains(&"degraded") || statuses.contains(&"not_applicable") {
        "degraded"
    } else {
        "healthy"
    };
    let http_status = if overall == "unhealthy" {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    let mut checks = serde_json::Map::new();
    checks.insert("database".into(), database);
    checks.insert("background_tasks".into(), background);
    if scale {
        checks.insert("redis".into(), redis_check);
    }
    let payload = json!({
        "status": overall,
        "uptime_seconds": round2(state.started_at.elapsed().as_secs_f64()),
        "checks": checks,
        "timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    });
    (http_status, Json(payload)).into_response()
}
