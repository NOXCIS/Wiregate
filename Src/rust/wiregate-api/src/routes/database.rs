// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Database settings, statistics, and connectivity tests, ported from
//! `routes/database_api.py` and `modules/DataBase/DatabaseAPI.py`.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

fn masked(value: &str) -> Value {
    Value::String(if value.is_empty() {
        String::new()
    } else {
        "***".into()
    })
}

fn config_payload(state: &AppState) -> Value {
    let dashboard = &state.dashboard;
    json!({
        "mode": state.settings.dashboard_type,
        "redis": {
            "host": dashboard.get_string("Database", "redis_host"),
            "port": dashboard.get_string("Database", "redis_port"),
            "db": dashboard.get_string("Database", "redis_db"),
            "password": masked(&state.settings.redis_password),
        },
        "postgres": {
            "host": dashboard.get_string("Database", "postgres_host"),
            "port": dashboard.get_string("Database", "postgres_port"),
            "db": dashboard.get_string("Database", "postgres_db"),
            "user": dashboard.get_string("Database", "postgres_user"),
            "password": masked(&state.settings.postgres_password),
            "ssl_mode": dashboard.get_string("Database", "postgres_ssl_mode"),
        },
        "cache": {
            "enabled": dashboard.get("Database", "cache_enabled", true)
                .and_then(|value| value.as_bool())
                .unwrap_or(true),
            "ttl": dashboard.get("Database", "cache_ttl", true)
                .and_then(|value| value.as_i64())
                .unwrap_or(300),
        },
    })
}

pub async fn get_database_config(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    Ok(Json(ok(config_payload(&state))))
}

pub async fn update_database_config(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(object) = body.as_object() else {
        return Err(ApiError::bad_request("No configuration data provided"));
    };
    for (group, prefix) in [("redis", "redis_"), ("postgres", "postgres_")] {
        if let Some(section) = object.get(group).and_then(Value::as_object) {
            for (key, value) in section {
                if key == "password" {
                    let supplied = text(Some(value));
                    if supplied.is_empty() || supplied == "***" {
                        continue;
                    }
                }
                state
                    .dashboard
                    .set("Database", &format!("{prefix}{key}"), value.clone())?;
            }
        }
    }
    if let Some(section) = object.get("cache").and_then(Value::as_object) {
        for (key, value) in section {
            state
                .dashboard
                .set("Database", &format!("cache_{key}"), value.clone())?;
        }
    }
    state.dashboard.save()?;
    Ok(Json(crate::error::ok_message(
        "Database configuration updated successfully",
        Value::Null,
    )))
}

pub async fn get_database_stats(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let ping_ok = state.store.ping().await.is_ok();
    let configurations = state.configuration_names();
    let mut total_peers = 0usize;
    for name in &configurations {
        if let Some(config) = state.configuration(name) {
            total_peers += config.peers.len();
        }
    }
    let redis_connected = if state.settings.dashboard_type.eq_ignore_ascii_case("scale") {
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
        match redis::Client::open(url) {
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
        }
    } else {
        false
    };
    Ok(Json(ok(json!({
        "total_peers": total_peers,
        "total_configurations": configurations.len(),
        "redis_connected": redis_connected,
        "postgres_connected": ping_ok,
    }))))
}

#[derive(Debug, Deserialize)]
struct TestEndpoint {
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: Value,
    #[serde(default)]
    db: Value,
    #[serde(default)]
    user: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    ssl_mode: String,
}

fn port_number(value: &Value, fallback: u16) -> u16 {
    value
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .or_else(|| value.as_str().and_then(|port| port.parse().ok()))
        .unwrap_or(fallback)
}

pub async fn test_database_connections(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if body
        .as_object()
        .map(|object| object.is_empty())
        .unwrap_or(true)
    {
        return Err(ApiError::bad_request("No configuration data provided"));
    }
    let mut data = Map::new();
    let mut all_ok = true;

    if let Some(redis_config) = body.get("redis") {
        let endpoint: TestEndpoint = serde_json::from_value(redis_config.clone())
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let port = port_number(&endpoint.port, 6379);
        let db = port_number(&endpoint.db, 0);
        let password = endpoint.password;
        let url = if password.is_empty() || password == "***" {
            format!("redis://{}:{port}/{db}", endpoint.host)
        } else {
            format!("redis://:{password}@{}:{port}/{db}", endpoint.host)
        };
        let result = async {
            let client = redis::Client::open(url)?;
            let mut connection = client.get_multiplexed_async_connection().await?;
            let pong: String = redis::cmd("PING").query_async(&mut connection).await?;
            Ok::<_, redis::RedisError>(pong)
        }
        .await;
        match result {
            Ok(_) => {
                data.insert(
                    "redis".into(),
                    json!({ "connected": true, "message": "Redis connection successful" }),
                );
            }
            Err(error) => {
                all_ok = false;
                data.insert(
                    "redis".into(),
                    json!({
                        "connected": false,
                        "message": format!("Redis connection failed: {error}"),
                    }),
                );
            }
        }
    }

    if let Some(postgres_config) = body.get("postgres") {
        let endpoint: TestEndpoint = serde_json::from_value(postgres_config.clone())
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let port = port_number(&endpoint.port, 5432);
        let ssl_mode = if endpoint.ssl_mode.is_empty() {
            "prefer".to_string()
        } else {
            endpoint.ssl_mode.clone()
        };
        let password = if endpoint.password == "***" {
            String::new()
        } else {
            endpoint.password
        };
        let url = format!(
            "postgres://{}:{}@{}:{port}/{}?sslmode={ssl_mode}",
            endpoint.user,
            password,
            endpoint.host,
            endpoint.db.as_str().unwrap_or_default()
        );
        let result = sqlx::any::install_default_drivers();
        let _ = result;
        match sqlx::AnyPool::connect(&url).await {
            Ok(pool) => {
                let ping = sqlx::query::<sqlx::Any>("SELECT 1").execute(&pool).await;
                pool.close().await;
                match ping {
                    Ok(_) => {
                        data.insert(
                            "postgres".into(),
                            json!({ "connected": true, "message": "PostgreSQL connection successful" }),
                        );
                    }
                    Err(error) => {
                        all_ok = false;
                        data.insert(
                            "postgres".into(),
                            json!({
                                "connected": false,
                                "message": format!("PostgreSQL connection failed: {error}"),
                            }),
                        );
                    }
                }
            }
            Err(error) => {
                all_ok = false;
                data.insert(
                    "postgres".into(),
                    json!({
                        "connected": false,
                        "message": format!("PostgreSQL connection failed: {error}"),
                    }),
                );
            }
        }
    }

    let response = if all_ok {
        ok(Value::Object(data))
    } else {
        crate::error::fail_data("One or more connections failed", Value::Object(data))
    };
    Ok(Json(response))
}

pub async fn clear_database_cache(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if !state.settings.dashboard_type.eq_ignore_ascii_case("scale") {
        return Ok(Json(crate::error::fail("Redis not available")));
    }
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
    let client = redis::Client::open(url).map_err(ApiError::internal)?;
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .map_err(ApiError::internal)?;
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg("wiregate:cache:*")
        .query_async(&mut connection)
        .await
        .map_err(ApiError::internal)?;
    if !keys.is_empty() {
        let _: usize = redis::cmd("DEL")
            .arg(&keys)
            .query_async(&mut connection)
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(Json(crate::error::ok_message(
        format!("Cleared {} cache entries", keys.len()),
        Value::Null,
    )))
}
