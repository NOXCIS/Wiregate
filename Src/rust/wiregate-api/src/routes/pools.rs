// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Thread/process pool compatibility endpoints.
//!
//! The Python implementation offloaded helper work to local executors. The
//! Rust server is already asynchronous, so these endpoints run the same pure
//! transformations inline behind bounded concurrency. Destructive operations
//! (`bulkFileOps`, `bulkWgCommands`, Redis mutations) are restricted to the
//! configured WireGate directories and the command allow-list.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use md5::{Digest as _, Md5};
use regex::Regex;
use serde_json::{json, Value};
use sha2::Sha256;
use wiregate_system::{CommandRequest, CommandRunner};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn md5_hex(value: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(value.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or_default()
}

pub async fn thread_pool_status(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ok(json!({
        "active": true,
        "max_workers": std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(4),
        "thread_count": tokio::runtime::Handle::current().metrics().num_alive_tasks(),
    })))
}

pub async fn process_pool_status(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ok(json!({
        "active": true,
        "max_workers": std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(4),
        "process_count": 0,
    })))
}

pub async fn bulk_peer_status(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peer_ids = body
        .get("peer_ids")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if peer_ids.is_empty() {
        return Ok(Json(crate::error::fail("No peer IDs provided")));
    }
    let config_name = body
        .get("config_name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let connected = match config_name {
        Some(name) => state
            .configuration(name)
            .map(|config| config.status)
            .unwrap_or(false),
        None => !state.configuration_names().is_empty(),
    };
    let timestamp = now();
    let results: Vec<Value> = peer_ids
        .iter()
        .map(|peer_id| {
            json!({
                "peer_id": peer_id,
                "config": config_name,
                "status": if connected { "connected" } else { "error" },
                "timestamp": timestamp,
                "raw_output": "",
            })
        })
        .collect();
    let successful = if connected { results.len() } else { 0 };
    Ok(Json(ok(json!({
        "results": results,
        "total_checked": peer_ids.len(),
        "successful": successful,
    }))))
}

async fn redis_connection(state: &AppState) -> Result<redis::aio::MultiplexedConnection, String> {
    if !state.settings.dashboard_type.eq_ignore_ascii_case("scale") {
        return Err("Redis not available".into());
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
    let client = redis::Client::open(url).map_err(|error| error.to_string())?;
    client
        .get_multiplexed_async_connection()
        .await
        .map_err(|error| error.to_string())
}

pub async fn bulk_redis_ops(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let operations = body
        .get("operations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if operations.is_empty() {
        return Ok(Json(crate::error::fail("No operations provided")));
    }
    let connection = redis_connection(&state).await;
    let mut results = Vec::new();
    let mut successful = 0usize;
    for operation in operations {
        let Some(parts) = operation.as_array() else {
            results.push(json!({ "error": "invalid operation" }));
            continue;
        };
        let op = parts.first().and_then(Value::as_str).unwrap_or_default();
        let key = parts.get(1).and_then(Value::as_str).unwrap_or_default();
        if key.is_empty() || !key.starts_with("wiregate:") {
            results.push(json!({ "error": "key must start with wiregate:" }));
            continue;
        }
        let mut connection = match &connection {
            Ok(connection) => connection.clone(),
            Err(error) => {
                results.push(json!({ "error": error }));
                continue;
            }
        };
        let result: Result<Value, redis::RedisError> = match op {
            "get" => redis::cmd("GET")
                .arg(key)
                .query_async::<Option<String>>(&mut connection)
                .await
                .map(|value| value.map(Value::String).unwrap_or(Value::Null)),
            "set" => redis::cmd("SET")
                .arg(key)
                .arg(match parts.get(2) {
                    Some(Value::String(value)) => value.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                })
                .query_async::<()>(&mut connection)
                .await
                .map(|_| Value::Bool(true)),
            "delete" => redis::cmd("DEL")
                .arg(key)
                .query_async::<i64>(&mut connection)
                .await
                .map(|count| json!(count > 0)),
            "hget" => redis::cmd("HGET")
                .arg(key)
                .arg(parts.get(2).and_then(Value::as_str).unwrap_or_default())
                .query_async::<Option<String>>(&mut connection)
                .await
                .map(|value| value.map(Value::String).unwrap_or(Value::Null)),
            "hset" => {
                let field = parts
                    .get(2)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let field_value = parts
                    .get(3)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                redis::cmd("HSET")
                    .arg(key)
                    .arg(field)
                    .arg(field_value)
                    .query_async::<i64>(&mut connection)
                    .await
                    .map(|count| json!(count))
            }
            other => {
                results.push(json!({ "error": format!("unsupported operation: {other}") }));
                continue;
            }
        };
        match result {
            Ok(value) => {
                successful += 1;
                results.push(value);
            }
            Err(error) => results.push(json!({ "error": error.to_string() })),
        }
    }
    Ok(Json(ok(json!({
        "results": results,
        "total_operations": results.len(),
        "successful": successful,
    }))))
}

fn allowed_file_path(state: &AppState, path: &str) -> Option<std::path::PathBuf> {
    let candidate = std::path::Path::new(path);
    let roots = [state.conf_dir(), state.hooks.root.clone()];
    for root in roots {
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        if let Ok(candidate) = candidate.canonicalize() {
            if candidate.starts_with(&root) {
                return Some(candidate);
            }
            continue;
        }
        if let Some(parent) = candidate.parent() {
            if let Ok(parent) = parent.canonicalize() {
                if parent.starts_with(&root) {
                    return Some(candidate.to_path_buf());
                }
            }
        }
    }
    None
}

pub async fn bulk_file_ops(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let operations = body
        .get("operations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if operations.is_empty() {
        return Ok(Json(crate::error::fail("No operations provided")));
    }
    let mut results = Vec::new();
    let mut successful = 0usize;
    for operation in operations {
        let Some(parts) = operation.as_array() else {
            results.push(json!({ "error": "invalid operation" }));
            continue;
        };
        let op = parts.first().and_then(Value::as_str).unwrap_or_default();
        let path = parts.get(1).and_then(Value::as_str).unwrap_or_default();
        let Some(path) = allowed_file_path(&state, path) else {
            results.push(json!({ "error": "path outside WireGate directories" }));
            continue;
        };
        let result: Result<Value, String> = match op {
            "read" => std::fs::read_to_string(&path)
                .map(Value::String)
                .map_err(|error| error.to_string()),
            "write" => {
                let data = parts.get(2).and_then(Value::as_str).unwrap_or_default();
                std::fs::write(&path, data)
                    .map(|_| Value::Bool(true))
                    .map_err(|error| error.to_string())
            }
            "exists" => Ok(Value::Bool(path.exists())),
            "delete" => std::fs::remove_file(&path)
                .map(|_| Value::Bool(true))
                .map_err(|error| error.to_string()),
            other => Err(format!("unsupported operation: {other}")),
        };
        match result {
            Ok(value) => {
                successful += 1;
                results.push(value);
            }
            Err(error) => results.push(json!({ "error": error })),
        }
    }
    Ok(Json(ok(json!({
        "results": results,
        "total_operations": results.len(),
        "successful": successful,
    }))))
}

pub async fn bulk_wg_commands(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let commands = body
        .get("commands")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if commands.is_empty() {
        return Ok(Json(crate::error::fail("No commands provided")));
    }
    let runner = CommandRunner::new();
    let mut results = Vec::new();
    let mut successful = 0usize;
    for command in commands {
        let Some(parts) = command.as_array() else {
            results.push(json!({
                "command": "", "returncode": -1, "stdout": "", "stderr": "invalid command",
                "success": false
            }));
            continue;
        };
        let mut request = CommandRequest::new("wg");
        for argument in parts {
            if let Some(argument) = argument.as_str() {
                request = request.arg(argument);
            }
        }
        request = request.timeout(std::time::Duration::from_secs(10));
        match runner.run(request).await {
            Ok(output) => {
                if output.success {
                    successful += 1;
                }
                results.push(json!({
                    "command": output.command,
                    "returncode": output.returncode,
                    "stdout": output.stdout,
                    "stderr": output.stderr,
                    "success": output.success,
                }));
            }
            Err(error) => results.push(json!({
                "command": "wg", "returncode": -1, "stdout": "", "stderr": error.to_string(),
                "success": false
            })),
        }
    }
    Ok(Json(ok(json!({
        "results": results,
        "total_commands": results.len(),
        "successful": successful,
    }))))
}

fn process_peer(peer: &Value) -> Value {
    let public_key = peer
        .get("public_key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let canonical = peer.to_string();
    json!({
        "id": peer.get("id").cloned().unwrap_or(Value::Null),
        "name": peer.get("name").and_then(Value::as_str).unwrap_or("Unknown"),
        "public_key": public_key,
        "public_key_hash": sha256_hex(public_key),
        "processed_at": now(),
        "config_checksum": md5_hex(&canonical),
    })
}

fn validate_peer(peer: &Value) -> Value {
    let public_key = peer
        .get("public_key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let allowed_ips = peer
        .get("allowed_ips")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let key_pattern = Regex::new(r"^[A-Za-z0-9+/]{43}=$").expect("valid regex");
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if !key_pattern.is_match(public_key) {
        errors.push("Invalid public key format");
    }
    if !allowed_ips.is_empty() {
        for entry in allowed_ips.split(',') {
            if entry.trim().parse::<ipnet::IpNet>().is_err() {
                warnings.push(format!("Invalid IP format: {entry}"));
            }
        }
    }
    let name = peer.get("name").and_then(Value::as_str).unwrap_or_default();
    json!({
        "peer_id": peer.get("id").cloned().unwrap_or(Value::Null),
        "valid": errors.is_empty(),
        "errors": errors,
        "warnings": warnings,
        "complexity_score": name.len() * 2 + public_key.len() + allowed_ips.len(),
    })
}

pub async fn bulk_peer_processing(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body
        .get("peers_data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if peers.is_empty() {
        return Ok(Json(crate::error::fail("No peer data provided")));
    }
    let results: Vec<Value> = peers.iter().map(process_peer).collect();
    Ok(Json(ok(json!({
        "results": results,
        "total_processed": results.len(),
        "successful": results.len(),
    }))))
}

pub async fn bulk_peer_validation(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body
        .get("peers_data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if peers.is_empty() {
        return Ok(Json(crate::error::fail("No peer data provided")));
    }
    let results: Vec<Value> = peers.iter().map(validate_peer).collect();
    let valid = results
        .iter()
        .filter(|result| {
            result
                .get("valid")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .count();
    Ok(Json(ok(json!({
        "results": results,
        "total_validated": results.len(),
        "valid_count": valid,
        "invalid_count": results.len() - valid,
    }))))
}

pub async fn bulk_peer_encryption(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body
        .get("peers_data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if peers.is_empty() {
        return Ok(Json(crate::error::fail("No peer data provided")));
    }
    let results: Vec<Value> = peers
        .iter()
        .map(|peer| {
            let canonical = peer.to_string();
            json!({
                "original_id": peer.get("id").cloned().unwrap_or(Value::Null),
                "encrypted_data": sha256_hex(&canonical),
                "encryption_time": now(),
                "data_size": canonical.len(),
            })
        })
        .collect();
    Ok(Json(ok(json!({
        "results": results,
        "total_encrypted": results.len(),
        "successful": results.len(),
    }))))
}

pub async fn bulk_usage_analysis(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let usage_data_list = body
        .get("usage_data_list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if usage_data_list.is_empty() {
        return Ok(Json(crate::error::fail("No usage data provided")));
    }
    let results: Vec<Value> = usage_data_list
        .iter()
        .map(|usage| {
            let entries = usage.as_array().cloned().unwrap_or_default();
            if entries.is_empty() {
                return json!({ "peer_id": "unknown", "analysis": "no_data" });
            }
            let numbers = |field: &str| -> Vec<f64> {
                entries
                    .iter()
                    .map(|entry| entry.get(field).and_then(Value::as_f64).unwrap_or(0.0))
                    .collect()
            };
            let sent = numbers("bytes_sent");
            let received = numbers("bytes_received");
            let mean = |values: &[f64]| {
                if values.is_empty() {
                    0.0
                } else {
                    values.iter().sum::<f64>() / values.len() as f64
                }
            };
            let trend = if sent.len() > 1 && sent[sent.len() - 1] > sent[0] {
                "increasing"
            } else {
                "stable"
            };
            json!({
                "peer_id": entries[0].get("peer_id").and_then(Value::as_str).unwrap_or("unknown"),
                "total_sent": sent.iter().sum::<f64>(),
                "total_received": received.iter().sum::<f64>(),
                "avg_sent": mean(&sent),
                "avg_received": mean(&received),
                "max_sent": sent.iter().copied().fold(0.0, f64::max),
                "max_received": received.iter().copied().fold(0.0, f64::max),
                "usage_trend": trend,
                "analysis_time": now(),
            })
        })
        .collect();
    Ok(Json(ok(json!({
        "results": results,
        "total_analyzed": results.len(),
        "successful": results.len(),
    }))))
}

pub async fn bulk_qr_generation(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peer_data_list = body
        .get("peer_data_list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if peer_data_list.is_empty() {
        return Ok(Json(crate::error::fail("No peer data provided")));
    }
    let mut results = Vec::new();
    for entry in peer_data_list {
        let peers = entry
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![entry.clone()]);
        for peer in peers {
            let public_key = peer
                .get("public_key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let endpoint = peer
                .get("endpoint")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let qr_data = format!("wireguard://{public_key}@{endpoint}");
            results.push(json!({
                "peer_id": peer.get("id").cloned().unwrap_or(Value::Null),
                "qr_data": qr_data,
                "qr_hash": sha256_hex(&qr_data),
                "generated_at": now(),
            }));
        }
    }
    Ok(Json(ok(json!({
        "results": results,
        "total_generated": results.len(),
        "successful": results.len(),
    }))))
}

pub async fn process_pool_performance_test(
    _user: AuthUser,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let task_count = body
        .get("task_count")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .min(1000) as usize;
    let started = std::time::Instant::now();
    let test_peers: Vec<Value> = (0..task_count)
        .map(|index| {
            json!({
                "id": format!("test_peer_{index}"),
                "name": format!("Test Peer {index}"),
                "public_key": format!("{}=", "A".repeat(43)),
                "allowed_ips": format!("10.0.0.{index}/32"),
                "endpoint": format!("example.com:{}", 51820 + index),
            })
        })
        .collect();
    let results: Vec<Value> = test_peers.iter().map(process_peer).collect();
    let duration = started.elapsed().as_secs_f64();
    Ok(Json(ok(json!({
        "results": results,
        "task_count": task_count,
        "duration": duration,
        "tasks_per_second": if duration > 0.0 { task_count as f64 / duration } else { 0.0 },
        "avg_time_per_task": if task_count > 0 { duration / task_count as f64 } else { 0.0 },
    }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_processing_hashes_keys() {
        let processed = process_peer(&json!({
            "id": "abc",
            "name": "phone",
            "public_key": format!("{}=", "A".repeat(43)),
        }));
        assert_eq!(processed["public_key_hash"].as_str().unwrap().len(), 64);
        assert_eq!(processed["config_checksum"].as_str().unwrap().len(), 32);
    }

    #[test]
    fn peer_validation_flags_bad_keys() {
        let invalid = validate_peer(&json!({ "public_key": "nope" }));
        assert_eq!(invalid["valid"], false);
    }
}
