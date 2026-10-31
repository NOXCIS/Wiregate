// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Shared live-update state fed by the dashboard WebSocket.

use dioxus::prelude::*;
use serde_json::{json, Value};

use crate::auth::use_auth;
use crate::platform::sleep_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Copy)]
pub struct Live {
    pub configurations: Signal<Vec<Value>>,
    pub system_status: Signal<Option<Value>>,
    pub traffic: Signal<Option<Value>>,
    pub status: Signal<ConnectionStatus>,
    pub last_event_at: Signal<f64>,
}

impl Default for Live {
    fn default() -> Self {
        Self::new()
    }
}

impl Live {
    pub fn new() -> Self {
        Self {
            configurations: Signal::new(Vec::new()),
            system_status: Signal::new(None),
            traffic: Signal::new(None),
            status: Signal::new(ConnectionStatus::Disconnected),
            last_event_at: Signal::new(0.0),
        }
    }

    pub fn set_configurations(&mut self, data: Value) {
        if let Value::Array(items) = data {
            self.configurations.set(items);
        }
    }
}

pub fn use_live() -> Live {
    use_context::<Live>()
}

/// Start the long-lived dashboard WebSocket. Safe to call once from the shell.
pub fn use_live_connection() {
    let auth = use_auth();
    let mut live = use_live();
    use_future(move || {
        let auth = auth.clone();
        async move {
            loop {
                if !auth.is_authenticated() {
                    sleep_ms(1500).await;
                    continue;
                }
                live.status.set(ConnectionStatus::Connecting);
                let socket = auth.api.websocket("/api/ws/dashboard").await;
                let mut socket = match socket {
                    Ok(socket) => socket,
                    Err(_) => {
                        live.status.set(ConnectionStatus::Disconnected);
                        sleep_ms(4000).await;
                        continue;
                    }
                };
                if socket
                    .send_json(&json!({ "action": "subscribe", "channel": "configurations" }))
                    .await
                    .is_err()
                {
                    live.status.set(ConnectionStatus::Disconnected);
                    sleep_ms(2000).await;
                    continue;
                }
                let _ = socket
                    .send_json(&json!({ "action": "subscribe", "channel": "system_status" }))
                    .await;
                let _ = socket
                    .send_json(&json!({ "action": "subscribe", "channel": "traffic_data" }))
                    .await;
                live.status.set(ConnectionStatus::Connected);
                while let Some(message) = socket.next_json().await {
                    let kind = message
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    match kind {
                        "configurations" | "configurations_update" => {
                            if let Some(data) = message.get("data") {
                                live.set_configurations(data.clone());
                                live.last_event_at.set(crate::now_millis());
                            }
                        }
                        "system_status" => {
                            if let Some(data) = message.get("data") {
                                live.system_status.set(Some(data.clone()));
                                live.last_event_at.set(crate::now_millis());
                            }
                        }
                        "traffic_data" => {
                            if let Some(data) = message.get("data") {
                                live.traffic.set(Some(data.clone()));
                            }
                        }
                        "connected" | "subscribed" | "unsubscribed" | "pong" => {}
                        _ => {}
                    }
                }
                let _ = socket.close().await;
                live.status.set(ConnectionStatus::Disconnected);
                sleep_ms(3000).await;
            }
        }
    });
}
