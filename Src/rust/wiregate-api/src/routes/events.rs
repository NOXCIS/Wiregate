// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! WebSocket routes: `/ws/dashboard` plus compatibility aliases.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{Local, Utc};
use serde_json::{json, Value};

use crate::auth::API_KEY_HEADER;
use crate::session::constant_time_equal;
use crate::state::AppState;

const CHANNELS: &[&str] = &[
    "configurations",
    "system_status",
    "peer_list",
    "traffic_data",
];

fn cookie(cookies: &str, name: &str) -> Option<String> {
    cookies.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key.trim() == name).then(|| value.trim().to_string())
    })
}

async fn websocket_user(state: &AppState, headers: &HeaderMap) -> Option<String> {
    if !state.dashboard.get_bool("Server", "auth_req") {
        return Some("anonymous".to_string());
    }
    if let Some(api_key) = headers
        .get(API_KEY_HEADER)
        .and_then(|value| value.to_str().ok())
    {
        if state.auth.verify_api_key(api_key).await {
            return Some("api-key".to_string());
        }
    }
    let cookies = headers
        .get("cookie")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let encrypted = cookie(cookies, "session")?;
    let session = state.sessions.decrypt(&encrypted)?;
    if session.session_id.is_empty() || session.username.is_empty() {
        return None;
    }
    if let Some(token) = cookie(cookies, "authToken") {
        if !constant_time_equal(&token, &session.auth_token) {
            return None;
        }
    } else if state.settings.secure_session {
        return None;
    }
    Some(session.username)
}

fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get("origin").and_then(|value| value.to_str().ok()) else {
        return true;
    };
    let Some(host) = headers.get("host").and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    let origin_host = parsed
        .host_str()
        .map(|value| match parsed.port() {
            Some(port) => format!("{value}:{port}"),
            None => value.to_string(),
        })
        .unwrap_or_default();
    origin_host.eq_ignore_ascii_case(host)
}

fn configurations_payload(state: &AppState) -> Value {
    let configs = state
        .configs
        .read()
        .map(|registry| {
            registry
                .list()
                .into_iter()
                .map(|config| config.to_dto())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!(configs)
}

fn peers_payload(state: &AppState, name: &str) -> Value {
    let Some(config) = state.configuration(name) else {
        return Value::Array(Vec::new());
    };
    json!(config
        .peers
        .iter()
        .map(|peer| peer.to_dto())
        .collect::<Vec<_>>())
}

fn system_payload(state: &AppState) -> Value {
    let collector = state.metrics.lock();
    match collector {
        Ok(mut collector) => {
            serde_json::to_value(collector.websocket_snapshot()).unwrap_or_else(|_| json!({}))
        }
        Err(_) => json!({}),
    }
}

fn traffic_payload(state: &AppState) -> Value {
    let mut data = serde_json::Map::new();
    if let Ok(registry) = state.configs.read() {
        for config in registry.list() {
            data.insert(
                config.name.clone(),
                json!({
                    "sent": 0,
                    "recv": 0,
                    "status": config.status,
                }),
            );
        }
    }
    Value::Object(data)
}

async fn send_json(socket: &mut WebSocket, payload: Value) -> bool {
    socket
        .send(Message::Text(payload.to_string().into()))
        .await
        .is_ok()
}

async fn dashboard_loop(mut socket: WebSocket, state: Arc<AppState>, username: String) {
    let timestamp = Local::now().to_rfc3339();
    if !send_json(
        &mut socket,
        json!({
            "type": "connected",
            "data": {
                "username": username,
                "timestamp": timestamp,
                "channels": CHANNELS,
            }
        }),
    )
    .await
    {
        return;
    }

    let mut subscribed: HashSet<String> = HashSet::new();
    let mut ticker = tokio::time::interval(Duration::from_secs(2));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else {
                    break;
                };
                let payload = match message {
                    Message::Text(text) => serde_json::from_str::<Value>(&text).ok(),
                    Message::Binary(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
                    Message::Close(_) => break,
                    _ => None,
                };
                let Some(payload) = payload else {
                    continue;
                };
                let action = payload.get("action").and_then(Value::as_str).unwrap_or_default();
                let channel = payload.get("channel").and_then(Value::as_str).unwrap_or_default();
                if action == "ping" {
                    if !send_json(&mut socket, json!({ "type": "pong" })).await {
                        break;
                    }
                    continue;
                }
                if !CHANNELS.contains(&channel) {
                    if !send_json(
                        &mut socket,
                        json!({ "type": "error", "message": format!("Unknown channel: {channel}") }),
                    )
                    .await
                    {
                        break;
                    }
                    continue;
                }
                if action == "subscribe" {
                    subscribed.insert(channel.to_string());
                    if !send_json(
                        &mut socket,
                        json!({ "type": "subscribed", "channel": channel }),
                    )
                    .await
                    {
                        break;
                    }
                    let configuration = payload
                        .get("configurationName")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let data = match channel {
                        "configurations" => Some(configurations_payload(&state)),
                        "system_status" => Some(system_payload(&state)),
                        "peer_list" => Some(peers_payload(&state, configuration)),
                        "traffic_data" => Some(traffic_payload(&state)),
                        _ => None,
                    };
                    if let Some(data) = data {
                        let payload = json!({
                            "type": channel,
                            "configurationName": configuration,
                            "data": data,
                            "timestamp": Utc::now().to_rfc3339(),
                        });
                        if !send_json(&mut socket, payload).await {
                            break;
                        }
                    }
                } else if action == "unsubscribe" {
                    subscribed.remove(channel);
                    if !send_json(
                        &mut socket,
                        json!({ "type": "unsubscribed", "channel": channel }),
                    )
                    .await
                    {
                        break;
                    }
                } else if !send_json(
                    &mut socket,
                    json!({ "type": "error", "message": format!("Unknown action: {action}") }),
                )
                .await
                {
                    break;
                }
            }
            _ = ticker.tick() => {
                if subscribed.contains("system_status") {
                    let payload = json!({
                        "type": "system_status",
                        "data": system_payload(&state),
                        "timestamp": Utc::now().to_rfc3339(),
                    });
                    if !send_json(&mut socket, payload).await {
                        break;
                    }
                }
                if subscribed.contains("configurations") {
                    let payload = json!({
                        "type": "configurations",
                        "data": configurations_payload(&state),
                        "timestamp": Utc::now().to_rfc3339(),
                    });
                    if !send_json(&mut socket, payload).await {
                        break;
                    }
                }
                if subscribed.contains("traffic_data") {
                    let payload = json!({
                        "type": "traffic_data",
                        "data": traffic_payload(&state),
                        "timestamp": Utc::now().to_rfc3339(),
                    });
                    if !send_json(&mut socket, payload).await {
                        break;
                    }
                }
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

async fn upgrade(ws: WebSocketUpgrade, state: Arc<AppState>, headers: HeaderMap) -> Response {
    if !origin_allowed(&headers) {
        return (axum::http::StatusCode::FORBIDDEN, "Invalid origin").into_response();
    }
    let Some(username) = websocket_user(&state, &headers).await else {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "Authentication required",
        )
            .into_response();
    };
    let state_clone = state.clone();
    ws.on_upgrade(move |socket| dashboard_loop(socket, state_clone, username))
}

use axum::response::IntoResponse;

pub async fn dashboard(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    upgrade(ws, state, headers).await
}

pub async fn live_stats(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    upgrade(ws, state, headers).await
}

pub async fn system_status(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    upgrade(ws, state, headers).await
}
