// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! CPS pattern library and adaptation endpoints, ported from
//! `routes/cps_patterns_api.py` and `routes/cps_adaptation_api.py`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::Local;
use md5::{Digest, Md5};
use serde_json::{json, Map, Value};
use wiregate_store::records;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

const PROTOCOLS: &[&str] = &["http_get", "http_response", "dns", "quic", "json"];

fn library_root(state: &AppState) -> PathBuf {
    let container = PathBuf::from("/WireGate/configs/cps_patterns");
    if container.exists() {
        return container;
    }
    PathBuf::from(&state.settings.configuration_path).join("configs/cps_patterns")
}

fn patterns_path(state: &AppState) -> PathBuf {
    library_root(state).join("patterns.json")
}

fn load_library(state: &AppState) -> Map<String, Value> {
    std::fs::read_to_string(patterns_path(state))
        .ok()
        .and_then(|content| serde_json::from_str::<Map<String, Value>>(&content).ok())
        .unwrap_or_else(|| {
            let mut by_protocol = Map::new();
            for protocol in PROTOCOLS {
                by_protocol.insert((*protocol).into(), json!(0));
            }
            let mut data = Map::new();
            data.insert("version".into(), json!("1.0"));
            data.insert(
                "created".into(),
                json!(Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()),
            );
            data.insert("patterns".into(), json!([]));
            data.insert(
                "statistics".into(),
                json!({"total_patterns": 0, "by_protocol": by_protocol}),
            );
            data
        })
}

fn save_library(state: &AppState, data: &Map<String, Value>) -> Result<(), ApiError> {
    let root = library_root(state);
    std::fs::create_dir_all(&root)?;
    for protocol in PROTOCOLS {
        std::fs::create_dir_all(root.join(protocol))?;
    }
    let path = patterns_path(state);
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(data)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn patterns(state: &AppState, protocol: Option<&str>) -> Vec<Value> {
    load_library(state)
        .get("patterns")
        .and_then(Value::as_array)
        .map(|patterns| {
            patterns
                .iter()
                .filter(|pattern| {
                    protocol
                        .map(|protocol| {
                            pattern.get("protocol").and_then(Value::as_str) == Some(protocol)
                        })
                        .unwrap_or(true)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn validate_pattern(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() {
        return Err("Pattern cannot be empty".into());
    }
    if !pattern.contains('<') && !pattern.contains("0x") {
        return Err("Pattern must contain CPS tags (<b>, <r>, or 0x hex values)".into());
    }
    if pattern.matches('<').count() != pattern.matches('>').count() {
        return Err("Unbalanced angle brackets".into());
    }
    for tag in ["<b", "<r", "<c", "<t"] {
        if let Some(start) = pattern.find(tag) {
            if !pattern[start..].contains('>') {
                return Err("Unclosed angle bracket".into());
            }
        }
    }
    Ok(())
}

fn pattern_id(protocol: &str, content: &str) -> String {
    let digest = Md5::digest(content.as_bytes());
    format!(
        "{protocol}_{}",
        digest
            .iter()
            .take(4)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

pub async fn cps_statistics(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let data = load_library(&state);
    Json(ok(data.get("statistics").cloned().unwrap_or_else(
        || json!({"total_patterns": 0, "by_protocol": {}}),
    )))
}

pub async fn cps_random(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(protocol): Path<String>,
) -> Json<ApiResponse<Value>> {
    if !PROTOCOLS.contains(&protocol.as_str()) {
        return Json(fail(format!(
            "Invalid protocol. Must be one of: {}",
            PROTOCOLS.join(", ")
        )));
    }
    let available = patterns(&state, Some(&protocol));
    if available.is_empty() {
        return Json(fail(format!(
            "No patterns available for protocol: {protocol}"
        )));
    }
    let index = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0))
        % available.len();
    let selected = &available[index];
    let pattern = selected
        .get("cps_pattern")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if pattern.trim().is_empty() {
        return Json(fail(format!(
            "Pattern retrieved but is empty for protocol: {protocol}"
        )));
    }
    Json(ApiResponse::ok_message(
        "Pattern retrieved successfully",
        json!({
            "cps_pattern": pattern,
            "pattern_id": selected.get("id").cloned().unwrap_or(Value::Null),
            "protocol": protocol,
        }),
    ))
}

pub async fn cps_all(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(protocol): Path<String>,
) -> Json<ApiResponse<Value>> {
    let available = patterns(&state, Some(&protocol));
    Json(ApiResponse::ok_message(
        format!("Retrieved {} patterns", available.len()),
        json!({"patterns": available, "count": available.len()}),
    ))
}

pub async fn add_cps_pattern(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let (Some(protocol), Some(content)) = (
        body.get("protocol").and_then(Value::as_str),
        body.get("cps_pattern").and_then(Value::as_str),
    ) else {
        return Json(fail("Missing required fields: protocol and cps_pattern"));
    };
    if !PROTOCOLS.contains(&protocol) {
        return Json(fail(format!(
            "Invalid protocol. Must be one of: {}",
            PROTOCOLS.join(", ")
        )));
    }
    if let Err(error) = validate_pattern(content) {
        return Json(fail(format!("Invalid CPS pattern format: {error}")));
    }
    let mut data = load_library(&state);
    let mut existing = data
        .get("patterns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let id = pattern_id(protocol, content);
    if existing.iter().any(|pattern| {
        pattern.get("id").and_then(Value::as_str) == Some(id.as_str())
            || pattern.get("cps_pattern").and_then(Value::as_str) == Some(content)
    }) {
        return Json(ok(json!({"message": "Pattern added successfully"})));
    }
    let mut metadata = body
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    metadata
        .entry("capture_date")
        .or_insert_with(|| json!(Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()));
    metadata
        .entry("source")
        .or_insert_with(|| json!("captured"));
    let pattern = json!({
        "id": id,
        "protocol": protocol,
        "cps_pattern": content,
        "metadata": metadata,
    });
    existing.push(pattern.clone());
    data.insert("patterns".into(), Value::Array(existing));
    let mut statistics = data
        .get("statistics")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    statistics.insert("total_patterns".into(), json!(patterns_count(&data)));
    let mut by_protocol = statistics
        .get("by_protocol")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let count = by_protocol
        .get(protocol)
        .and_then(Value::as_i64)
        .unwrap_or(0)
        + 1;
    by_protocol.insert(protocol.into(), json!(count));
    statistics.insert("by_protocol".into(), Value::Object(by_protocol));
    data.insert("statistics".into(), Value::Object(statistics));
    if let Err(error) = save_library(&state, &data) {
        return Json(fail(format!("Failed to add pattern: {error}")));
    }
    let root = library_root(&state);
    let _ = std::fs::create_dir_all(root.join(protocol));
    let _ = std::fs::write(
        root.join(protocol).join(format!("{id}.json")),
        serde_json::to_vec_pretty(&pattern).unwrap_or_default(),
    );
    Json(ok(json!({"message": "Pattern added successfully"})))
}

fn patterns_count(data: &Map<String, Value>) -> usize {
    data.get("patterns")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

pub async fn delete_cps_pattern(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Value>> {
    let mut data = load_library(&state);
    let Some(existing) = data.get("patterns").and_then(Value::as_array).cloned() else {
        return Json(fail("Pattern not found or deletion failed"));
    };
    let mut removed_protocol = None;
    let filtered = existing
        .into_iter()
        .filter(|pattern| {
            let matches = pattern.get("id").and_then(Value::as_str) == Some(id.as_str());
            if matches {
                removed_protocol = pattern
                    .get("protocol")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            !matches
        })
        .collect::<Vec<_>>();
    if removed_protocol.is_none() {
        return Json(fail("Pattern not found or deletion failed"));
    }
    if let Some(protocol) = removed_protocol {
        let _ = std::fs::remove_file(
            library_root(&state)
                .join(&protocol)
                .join(format!("{id}.json")),
        );
    }
    data.insert("patterns".into(), Value::Array(filtered));
    let mut statistics = data
        .get("statistics")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    statistics.insert("total_patterns".into(), json!(patterns_count(&data)));
    let mut by_protocol = Map::new();
    for protocol in PROTOCOLS {
        let count = data
            .get("patterns")
            .and_then(Value::as_array)
            .map(|patterns| {
                patterns
                    .iter()
                    .filter(|pattern| {
                        pattern.get("protocol").and_then(Value::as_str) == Some(*protocol)
                    })
                    .count()
            })
            .unwrap_or(0);
        by_protocol.insert((*protocol).into(), json!(count));
    }
    statistics.insert("by_protocol".into(), Value::Object(by_protocol));
    data.insert("statistics".into(), Value::Object(statistics));
    if let Err(error) = save_library(&state, &data) {
        return Json(fail(format!("Failed to delete pattern: {error}")));
    }
    Json(ok(json!({"message": "Pattern deleted successfully"})))
}

// ---------------------------------------------------------------------------
// Adaptation
// ---------------------------------------------------------------------------

async fn metrics_rows_async(
    state: &AppState,
    name: &str,
) -> Result<Vec<Map<String, Value>>, ApiError> {
    Ok(state.store.list(&records::cps_metrics_table(name)).await?)
}

pub async fn adaptation_stats(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if state.configuration(&name).is_none() {
        return Ok(Json(fail("Configuration not found")));
    }
    let rows = metrics_rows_async(&state, &name).await?;
    let mut best = rows
        .iter()
        .filter(|row| {
            row.get("connection_attempts")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                >= 3
        })
        .cloned()
        .collect::<Vec<_>>();
    best.sort_by(|left, right| {
        let left_score = left
            .get("performance_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let right_score = right
            .get("performance_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        right_score
            .partial_cmp(&left_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let poor = rows
        .iter()
        .filter(|row| {
            row.get("performance_score")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                < 0.3
                && row
                    .get("connection_attempts")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    >= 5
        })
        .count();
    Ok(Json(ok(json!({
        "total_tracked_patterns": best.len() + poor,
        "top_performing": best.len(),
        "poor_performing": poor,
        "adaptation_threshold": 0.3,
        "best_pattern_score": best.first()
            .and_then(|row| row.get("performance_score"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    }))))
}

fn pick_pattern(state: &AppState, protocol: &str, current: &str) -> String {
    let available = patterns(state, Some(protocol));
    if available.is_empty() {
        return current.to_string();
    }
    let index = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0))
        % available.len();
    available[index]
        .get("cps_pattern")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| current.to_string())
}

pub async fn trigger_adaptation(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(config) = state.configuration(&name) else {
        return Ok(Json(fail("Configuration not found")));
    };
    let problematic = metrics_rows_async(&state, &name).await?.iter().any(|row| {
        row.get("performance_score")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            < 0.3
            && row
                .get("connection_attempts")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                >= 5
    });
    if !problematic {
        return Ok(Json(ok(json!({"adapted": false}))));
    }
    let reference = config.peers.first().cloned().unwrap_or_default();
    let protocols = ["quic", "http_get", "dns", "json", "http_response"];
    let current = [
        reference.i1.clone(),
        reference.i2.clone(),
        reference.i3.clone(),
        reference.i4.clone(),
        reference.i5.clone(),
    ];
    let adapted = protocols
        .iter()
        .zip(current.iter())
        .map(|(protocol, current)| pick_pattern(&state, protocol, current))
        .collect::<Vec<_>>();
    let mut fields = Map::new();
    for (index, value) in adapted.iter().enumerate() {
        fields.insert(format!("I{}", index + 1), json!(value));
    }
    for peer in &config.peers {
        state
            .store
            .update(&records::peer_table(&name), &peer.id, &fields)
            .await?;
    }
    Ok(Json(ApiResponse::ok_message(
        "CPS patterns adapted successfully",
        json!({
            "adapted": true,
            "patterns": {
                "i1": adapted[0],
                "i2": adapted[1],
                "i3": adapted[2],
                "i4": adapted[3],
                "i5": adapted[4],
            }
        }),
    )))
}

#[derive(serde::Deserialize)]
pub struct LimitQuery {
    pub limit: Option<usize>,
}

pub async fn best_patterns(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Query(query): Query<LimitQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if state.configuration(&name).is_none() {
        return Ok(Json(fail("Configuration not found")));
    }
    let limit = query.limit.unwrap_or(10).clamp(1, 50);
    let rows = metrics_rows_async(&state, &name).await?;
    let mut best = rows
        .iter()
        .filter(|row| {
            row.get("connection_attempts")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                >= 3
        })
        .cloned()
        .collect::<Vec<_>>();
    best.sort_by(|left, right| {
        right
            .get("performance_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .partial_cmp(
                &left
                    .get("performance_score")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    best.truncate(limit);
    let poor = rows
        .iter()
        .filter(|row| {
            row.get("performance_score")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                < 0.3
                && row
                    .get("connection_attempts")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    >= 5
        })
        .cloned()
        .collect::<Vec<_>>();
    Ok(Json(ok(json!({
        "best_patterns": best,
        "poor_patterns": poor,
        "total_best": best.len(),
        "total_poor": poor.len(),
    }))))
}
