// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Traffic-weir rate limiting endpoints, ported from `routes/traffic_weir_api.py`.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde_json::{json, Map, Value};
use wiregate_store::records;
use wiregate_system::WeirEntry;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ApiError};
use crate::state::AppState;

async fn persist_limit(
    state: &AppState,
    interface: &str,
    peer_id: &str,
    upload: i64,
    download: i64,
    scheduler: &str,
) -> Result<(), ApiError> {
    let mut fields = Map::new();
    fields.insert("upload_rate_limit".into(), json!(upload));
    fields.insert("download_rate_limit".into(), json!(download));
    fields.insert("scheduler_type".into(), json!(scheduler));
    state
        .store
        .update(&records::peer_table(interface), peer_id, &fields)
        .await?;
    Ok(())
}

pub async fn set_peer_rate_limit(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let interface = body
        .get("interface")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let peer_key = body
        .get("peer_key")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace(' ', "+");
    let upload = body
        .get("upload_rate")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let download = body
        .get("download_rate")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let scheduler = body
        .get("scheduler_type")
        .and_then(Value::as_str)
        .unwrap_or("htb")
        .to_string();
    let Some(mut config) = state.configuration(&interface) else {
        return Ok(Json(fail(format!("Interface {interface} not found"))));
    };
    let Some(peer) = config.peers.iter().find(|peer| peer.id == peer_key) else {
        return Ok(Json(fail(format!(
            "Peer {peer_key} not found in interface {interface}"
        ))));
    };
    let peer_id = peer.id.clone();
    let allowed_ip = peer.allowed_ip.clone();
    persist_limit(&state, &interface, &peer_id, upload, download, &scheduler).await?;
    let protocol = config.protocol().command();
    if let Some(peer) = config.peers.iter_mut().find(|peer| peer.id == peer_id) {
        peer.upload_rate_limit = upload;
        peer.download_rate_limit = download;
        peer.scheduler_type = scheduler.clone();
    }
    state.store_configuration(config.clone());
    let outcome = state
        .weir
        .apply(wiregate_system::PeerLimitRequest {
            interface: &interface,
            protocol: &protocol,
            peer: &peer_id,
            upload_rate: upload,
            download_rate: download,
            allowed_ips: &allowed_ip,
            scheduler: &scheduler,
        })
        .await;
    Ok(Json(if outcome.success {
        ok_message(outcome.message)
    } else {
        fail(outcome.message)
    }))
}

fn ok_message(message: String) -> ApiResponse<Value> {
    ApiResponse::ok_message(message, Value::Null)
}

pub async fn set_peer_rate_limits_batch(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let interface = body
        .get("interface")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let Some(mut config) = state.configuration(&interface) else {
        return Ok(Json(fail(format!("Interface {interface} not found"))));
    };
    let Some(peers) = body.get("peers").and_then(Value::as_array) else {
        return Ok(Json(fail("Missing peers")));
    };
    let mut entries = Vec::new();
    for entry in peers {
        let Some(peer_key) = entry.get("peer_key").and_then(Value::as_str) else {
            continue;
        };
        let Some(peer) = config.peers.iter().find(|peer| peer.id == peer_key) else {
            continue;
        };
        let peer_id = peer.id.clone();
        let allowed_ip = peer.allowed_ip.clone();
        let upload = entry
            .get("upload_rate")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let download = entry
            .get("download_rate")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let scheduler = entry
            .get("scheduler_type")
            .and_then(Value::as_str)
            .unwrap_or("htb")
            .to_string();
        persist_limit(&state, &interface, &peer_id, upload, download, &scheduler).await?;
        if let Some(peer) = config.peers.iter_mut().find(|peer| peer.id == peer_id) {
            peer.upload_rate_limit = upload;
            peer.download_rate_limit = download;
            peer.scheduler_type = scheduler.clone();
        }
        entries.push(WeirEntry {
            peer: peer_id,
            upload_rate: upload,
            download_rate: download,
            allowed_ips: allowed_ip,
            scheduler,
        });
    }
    state.store_configuration(config.clone());
    let outcome = state
        .weir
        .reapply_batch(&interface, config.protocol().command(), &entries)
        .await;
    if outcome.success {
        Ok(Json(ApiResponse::ok_message(
            outcome.message,
            json!({"count": entries.len()}),
        )))
    } else {
        Ok(Json(fail(outcome.message)))
    }
}

pub async fn remove_peer_rate_limits_batch(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let interface = body
        .get("interface")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let Some(mut config) = state.configuration(&interface) else {
        return Ok(Json(fail(format!("Interface {interface} not found"))));
    };
    let Some(peers) = body.get("peers").and_then(Value::as_array) else {
        return Ok(Json(fail("Missing peers")));
    };
    let keys = peers
        .iter()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let mut fields = Map::new();
    fields.insert("upload_rate_limit".into(), Value::Null);
    fields.insert("download_rate_limit".into(), Value::Null);
    fields.insert("scheduler_type".into(), Value::Null);
    for key in &keys {
        state
            .store
            .update(&records::peer_table(&interface), key, &fields)
            .await?;
        if let Some(peer) = config.peers.iter_mut().find(|peer| &peer.id == key) {
            let scheduler = if peer.scheduler_type.is_empty() {
                "htb".to_string()
            } else {
                peer.scheduler_type.clone()
            };
            let allowed_ip = peer.allowed_ip.clone();
            let peer_id = peer.id.clone();
            peer.upload_rate_limit = 0;
            peer.download_rate_limit = 0;
            peer.scheduler_type.clear();
            let _ = state
                .weir
                .remove(
                    &interface,
                    config.protocol().command(),
                    &peer_id,
                    &allowed_ip,
                    &scheduler,
                )
                .await;
        }
    }
    state.store_configuration(config.clone());
    Ok(Json(ApiResponse::ok_message(
        format!(
            "Batch mode successfully removed rate limits for {} peer(s) on interface {interface}",
            keys.len()
        ),
        json!({"count": keys.len()}),
    )))
}

#[derive(serde::Deserialize)]
pub struct LimitQuery {
    pub interface: Option<String>,
    #[serde(rename = "peer_key")]
    pub peer_key: Option<String>,
}

pub async fn get_peer_rate_limit(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<LimitQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let interface = query.interface.unwrap_or_default();
    let peer_key = query.peer_key.unwrap_or_default().replace(' ', "+");
    let Some(config) = state.configuration(&interface) else {
        return Ok(Json(fail(format!("Interface {interface} not found"))));
    };
    let Some(peer) = config.peers.iter().find(|peer| peer.id == peer_key) else {
        return Ok(Json(fail(format!(
            "Peer {peer_key} not found in interface {interface}"
        ))));
    };
    Ok(Json(ApiResponse::ok_message(
        "Rate limits retrieved successfully",
        json!({
            "upload_rate": peer.upload_rate_limit as f64,
            "download_rate": peer.download_rate_limit as f64,
            "scheduler_type": if peer.scheduler_type.is_empty() { "htb" } else { &peer.scheduler_type },
        }),
    )))
}

pub async fn remove_peer_rate_limit(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(interface) = body.get("interface").and_then(Value::as_str) else {
        return Ok(Json(fail("Missing required parameters")));
    };
    let Some(peer_key) = body.get("peer_key").and_then(Value::as_str) else {
        return Ok(Json(fail("Missing required parameters")));
    };
    let Some(mut config) = state.configuration(interface) else {
        return Ok(Json(fail(format!("Interface {interface} not found"))));
    };
    let Some(peer_position) = config.peers.iter().position(|peer| peer.id == peer_key) else {
        return Ok(Json(fail(format!(
            "Peer {peer_key} not found in interface {interface}"
        ))));
    };
    let mut fields = Map::new();
    fields.insert("upload_rate_limit".into(), Value::Null);
    fields.insert("download_rate_limit".into(), Value::Null);
    fields.insert("scheduler_type".into(), Value::Null);
    let protocol = config.protocol().command();
    let peer = &mut config.peers[peer_position];
    let peer_id = peer.id.clone();
    let allowed_ip = peer.allowed_ip.clone();
    state
        .store
        .update(&records::peer_table(interface), &peer_id, &fields)
        .await?;
    let scheduler = if peer.scheduler_type.is_empty() {
        "htb".to_string()
    } else {
        peer.scheduler_type.clone()
    };
    let outcome = state
        .weir
        .remove(interface, &protocol, &peer_id, &allowed_ip, &scheduler)
        .await;
    peer.upload_rate_limit = 0;
    peer.download_rate_limit = 0;
    peer.scheduler_type.clear();
    state.store_configuration(config.clone());
    Ok(Json(if outcome.success {
        ok_message(outcome.message)
    } else {
        fail(outcome.message)
    }))
}

pub async fn get_interface_scheduler(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<LimitQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(interface) = query.interface else {
        return Json(fail("Missing interface"));
    };
    let Some(config) = state.configuration(&interface) else {
        return Json(fail(format!("Interface {interface} not found")));
    };
    let limited = config.peers.iter().find(|peer| {
        !peer.scheduler_type.trim().is_empty()
            && (peer.upload_rate_limit > 0 || peer.download_rate_limit > 0)
    });
    match limited {
        Some(peer) => Json(ApiResponse::ok_message(
            "Interface scheduler type retrieved successfully",
            json!({
                "scheduler_type": peer.scheduler_type,
                "locked": true,
            }),
        )),
        None => Json(ApiResponse::ok_message(
            "No rate-limited peers found",
            json!({"scheduler_type": "htb", "locked": false}),
        )),
    }
}

pub async fn nuke_interface(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(interface) = body.get("interface").and_then(Value::as_str) else {
        return Json(fail("Missing interface parameter"));
    };
    let Some(config) = state.configuration(interface) else {
        return Json(fail(format!("Interface {interface} not found")));
    };
    let protocol = config.protocol().command();
    if protocol != "wg" && protocol != "awg" {
        return Json(fail(format!("Invalid or unsupported protocol: {protocol}")));
    }
    let outcome = state.weir.nuke(interface, protocol).await;
    Json(if outcome.success {
        ok_message(outcome.message)
    } else {
        fail(outcome.message)
    })
}
