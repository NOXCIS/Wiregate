// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Peer management and share-link routes, ported from `routes/core/peers.py`.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{Local, NaiveDateTime, Utc};
use ipnet::IpNet;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;
use wiregate_domain::config_file::Protocol;
use wiregate_domain::{keys, Configuration, Peer};
use wiregate_store::{records, PeerRepository};
use wiregate_system::PeerSetOptions;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

fn body_peers(data: &Value) -> Vec<String> {
    data.get("peers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str().map(ToString::to_string).or_else(|| {
                        item.get("id")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn string_field(data: &Value, key: &str) -> Option<String> {
    data.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn int_field(data: &Value, key: &str) -> Option<i64> {
    data.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn bool_field(data: &Value, key: &str) -> Option<bool> {
    data.get(key).and_then(|value| {
        value.as_bool().or_else(|| {
            value.as_str().and_then(|text| match text {
                "true" | "1" | "yes" => Some(true),
                "false" | "0" | "no" => Some(false),
                _ => None,
            })
        })
    })
}

fn allowed_ips(data: &Value) -> Vec<String> {
    match data.get("allowed_ips") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Every unused host address in the interface networks.
fn available_addresses(config: &Configuration, _all: bool) -> Vec<String> {
    let mut used: HashSet<IpAddr> = HashSet::new();
    for peer in config.peers.iter().chain(config.restricted_peers.iter()) {
        for entry in peer.allowed_ip.split(',') {
            if let Some(address) = wiregate_domain::ip::host_address(entry) {
                used.insert(address);
            }
        }
    }
    for entry in config.address.split(',') {
        if let Some(address) = wiregate_domain::ip::host_address(entry) {
            used.insert(address);
        }
    }

    let mut available = Vec::new();
    for entry in config.address.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Ok(network) = entry.parse::<IpNet>() else {
            continue;
        };
        let mut count = 0usize;
        match network {
            IpNet::V4(net) => {
                let start = u32::from(net.network()).saturating_add(1);
                let end = u32::from(net.broadcast()).saturating_sub(1);
                for candidate in start..=end {
                    let address = IpAddr::V4(candidate.into());
                    if !used.contains(&address) {
                        // Python's getAvailableIP returns host networks (each
                        // host compressed to /32), and the add/update peer
                        // endpoints compare allowed_ips against this list
                        // verbatim.
                        available.push(format!("{address}/32"));
                    }
                }
            }
            IpNet::V6(net) => {
                let start = u128::from(net.network()).saturating_add(1);
                let end = u128::from(net.broadcast()).saturating_sub(1);
                let mut candidate = start;
                while candidate <= end {
                    let address = IpAddr::V6(candidate.into());
                    if !used.contains(&address) {
                        available.push(format!("{address}/128"));
                        count += 1;
                        // A /64 holds 2^64 addresses; enumerating them all
                        // exhausts memory. The UI only needs a bounded page
                        // of candidates for both allocation modes.
                        if count > 255 {
                            break;
                        }
                    }
                    candidate = candidate.saturating_add(1);
                }
            }
        }
    }
    available
}

fn persist_config(state: &AppState, config: Configuration) -> Result<(), ApiError> {
    config
        .write()
        .map_err(|error| ApiError::internal(format!("Failed to write configuration: {error}")))?;
    state.store_configuration(config);
    Ok(())
}

fn add_peer_to_config(
    state: &AppState,
    name: &str,
    peer: &Peer,
) -> Result<Configuration, ApiError> {
    let Some(mut config) = state.configuration(name) else {
        return Err(ApiError::not_found("Configuration does not exist"));
    };
    if let Some(existing) = config.peers.iter_mut().find(|item| item.id == peer.id) {
        *existing = peer.clone();
    } else {
        config.peers.push(peer.clone());
    }
    persist_config(state, config.clone())?;
    Ok(config)
}

fn set_live_peer(state: &Arc<AppState>, name: &str, peer: &Peer) {
    if !state
        .configuration(name)
        .map(|config| config.status)
        .unwrap_or(false)
    {
        return;
    }
    let state = state.clone();
    let name = name.to_string();
    let peer = peer.clone();
    tokio::spawn(async move {
        let variant = state.variant_for(&name);
        let options = PeerSetOptions {
            allowed_ips: Some(peer.allowed_ip.clone()),
            preshared_key: (!peer.preshared_key.is_empty()).then(|| peer.preshared_key.clone()),
            persistent_keepalive: (peer.keepalive > 0).then_some(peer.keepalive as u32),
            ..PeerSetOptions::default()
        };
        if let Err(error) = state.wg.add_peer(&name, variant, &peer.id, &options).await {
            tracing::warn!(configuration = %name, %error, "failed to add peer to live interface");
        }
    });
}

fn remove_live_peer(state: &Arc<AppState>, name: &str, peer_id: &str) {
    if !state
        .configuration(name)
        .map(|config| config.status)
        .unwrap_or(false)
    {
        return;
    }
    let state = state.clone();
    let name = name.to_string();
    let peer_id = peer_id.to_string();
    tokio::spawn(async move {
        let variant = state.variant_for(&name);
        if let Err(error) = state.wg.remove_peer(&name, variant, &peer_id).await {
            tracing::warn!(configuration = %name, %error, "failed to remove peer from live interface");
        }
    });
}

/// Restrict a peer on behalf of the background job scheduler.
pub async fn restrict_peer(
    state: &Arc<AppState>,
    config_name: &str,
    peer_id: &str,
) -> Result<bool, ApiError> {
    let Some(mut config) = state.configuration(config_name) else {
        return Err(ApiError::not_found("Configuration does not exist"));
    };
    let Some(index) = config.peers.iter().position(|peer| peer.id == peer_id) else {
        return Ok(false);
    };
    let peer = config.peers.remove(index);
    if !config
        .restricted_peers
        .iter()
        .any(|item| item.id == peer_id)
    {
        config.restricted_peers.push(peer.clone());
    }
    let repository = PeerRepository::new(&state.store, config_name);
    repository.save_restricted(&peer).await?;
    repository.delete(peer_id).await?;
    remove_live_peer(state, config_name, peer_id);
    persist_config(state, config)?;
    Ok(true)
}

/// Restore a restricted peer on behalf of the background job scheduler.
pub async fn allow_peer(
    state: &Arc<AppState>,
    config_name: &str,
    peer_id: &str,
) -> Result<bool, ApiError> {
    let Some(mut config) = state.configuration(config_name) else {
        return Err(ApiError::not_found("Configuration does not exist"));
    };
    let repository = PeerRepository::new(&state.store, config_name);
    let Some(peer) = repository
        .list_restricted()
        .await?
        .into_iter()
        .find(|peer| peer.id == peer_id)
    else {
        return Ok(false);
    };
    repository.save(&peer).await?;
    repository.move_from_restricted(peer_id).await?;
    config.restricted_peers.retain(|item| item.id != peer_id);
    if let Some(existing) = config.peers.iter_mut().find(|item| item.id == peer.id) {
        *existing = peer.clone();
    } else {
        config.peers.push(peer.clone());
    }
    persist_config(state, config)?;
    set_live_peer(state, config_name, &peer);
    Ok(true)
}

/// Delete a peer on behalf of the background job scheduler.
pub async fn delete_peer(
    state: &Arc<AppState>,
    config_name: &str,
    peer_id: &str,
) -> Result<bool, ApiError> {
    let Some(mut config) = state.configuration(config_name) else {
        return Err(ApiError::not_found("Configuration does not exist"));
    };
    config.restricted_peers.retain(|item| item.id != peer_id);
    let Some(index) = config.peers.iter().position(|peer| peer.id == peer_id) else {
        persist_config(state, config)?;
        return Ok(false);
    };
    let peer = config.peers.remove(index);
    let repository = PeerRepository::new(&state.store, config_name);
    repository.save_deleted(&peer).await?;
    repository.delete(peer_id).await?;
    remove_live_peer(state, config_name, peer_id);
    persist_config(state, config)?;
    Ok(true)
}

fn safe_filename(name: &str, configuration: &str) -> String {
    let mut filename = if name.trim().is_empty() {
        "UntitledPeer".to_string()
    } else {
        name.replace(' ', "")
    };
    filename.push('_');
    filename.push_str(configuration);
    for illegal in [
        ".", ",", "/", "?", "<", ">", "\\", ":", "*", "|", "\"", "com1", "com2", "com3", "com4",
        "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6",
        "lpt7", "lpt8", "lpt9", "con", "nul", "prn",
    ] {
        filename = filename.replace(illegal, "");
    }
    filename
}

pub fn peer_file(config: &Configuration, peer: &Peer) -> Value {
    let mut text = format!(
        "[Interface]\nPrivateKey = {}\nAddress = {}\nMTU = {}\n",
        peer.private_key, peer.allowed_ip, peer.mtu
    );
    if !peer.dns.is_empty() {
        text.push_str(&format!("DNS = {}\n", peer.dns));
    }
    if config.protocol() == Protocol::AmneziaWg {
        for (key, value) in [
            ("Jc", &config.jc),
            ("Jmin", &config.jmin),
            ("Jmax", &config.jmax),
            ("S1", &config.s1),
            ("S2", &config.s2),
            ("H1", &config.h1),
            ("H2", &config.h2),
            ("H3", &config.h3),
            ("H4", &config.h4),
        ] {
            if !value.is_empty() {
                text.push_str(&format!("{key} = {value}\n"));
            }
        }
        for (key, peer_value, config_value) in [
            ("I1", &peer.i1, &config.i1),
            ("I2", &peer.i2, &config.i2),
            ("I3", &peer.i3, &config.i3),
            ("I4", &peer.i4, &config.i4),
            ("I5", &peer.i5, &config.i5),
        ] {
            let value = if !peer_value.is_empty() {
                peer_value.as_str()
            } else {
                config_value.as_str()
            };
            if !value.is_empty() {
                text.push_str(&format!("{key} = {value}\n"));
            }
        }
    }
    let endpoint = peer.remote_endpoint.trim();
    text.push_str(&format!(
        "\n[Peer]\nPublicKey = {}\nAllowedIPs = {}\nEndpoint = {}:{}\nPersistentKeepalive = {}\n",
        config.public_key, peer.endpoint_allowed_ip, endpoint, config.listen_port, peer.keepalive
    ));
    if !peer.preshared_key.is_empty() {
        text.push_str(&format!("PresharedKey = {}\n", peer.preshared_key));
    }
    if peer.wgtcptunnel_enabled {
        text.push_str("WgTcpTunnel = true\n");
    }
    json!({
        "fileName": safe_filename(&peer.name, &config.name),
        "file": text,
    })
}

#[derive(Debug, Deserialize)]
pub struct PeerQuery {
    #[serde(default, alias = "peer")]
    pub id: Option<String>,
    #[serde(default)]
    pub tls_allow_self_signed: Option<bool>,
    #[serde(default)]
    pub tls_skip_verification: Option<bool>,
}

pub async fn add_peers(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(mut config) = state.configuration(&config_name) else {
        return Ok(Json(fail("Configuration does not exist")));
    };
    let bulk = bool_field(&data, "bulkAdd").unwrap_or(false);
    let bulk_amount = int_field(&data, "bulkAddAmount").unwrap_or(0);
    let bulk_preshared = bool_field(&data, "preshared_key_bulkAdd").unwrap_or(false);
    let public_key = string_field(&data, "public_key").unwrap_or_default();
    let ips = allowed_ips(&data);
    let defaults = state.peer_defaults();
    let dns = string_field(&data, "DNS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| defaults.dns.clone());
    let endpoint_allowed_ip = string_field(&data, "endpoint_allowed_ip")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| defaults.endpoint_allowed_ip.clone());
    let mut mtu = int_field(&data, "mtu").unwrap_or(defaults.mtu as i64);
    if !(0..=1460).contains(&mtu) {
        mtu = defaults.mtu as i64;
    }
    let mut keepalive = int_field(&data, "keepalive").unwrap_or(defaults.keepalive as i64);
    if keepalive < 0 {
        keepalive = defaults.keepalive as i64;
    }
    let wgtcptunnel = bool_field(&data, "wgtcptunnel_enabled").unwrap_or(false);

    if !config.status {
        let variant = state.variant_for(&config.name);
        if let Err(error) = state.wg.up(&config.name, variant).await {
            return Ok(Json(fail(format!(
                "Failed to start configuration: {error}"
            ))));
        }
        config.status = true;
        state.store_configuration(config.clone());
    }

    if bulk {
        if bulk_amount < 1 {
            return Ok(Json(fail("Please specify amount of peers you want to add")));
        }
        let available = available_addresses(&config, false);
        if available.is_empty() {
            return Ok(Json(fail("No more available IP can assign")));
        }
        if bulk_amount as usize > available.len() {
            return Ok(Json(fail(format!(
                "The maximum number of peers can add is {}",
                available.len()
            ))));
        }
        let timestamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let mut created = Vec::new();
        for (index, address) in available.into_iter().take(bulk_amount as usize).enumerate() {
            let private_key = keys::generate_private_key();
            let Ok(new_public_key) = keys::public_key(&private_key) else {
                return Ok(Json(fail(format!(
                    "Failed to generate public key for peer {}",
                    index + 1
                ))));
            };
            let preshared_key = if bulk_preshared {
                keys::generate_preshared_key()
            } else {
                String::new()
            };
            let mut peer = Peer {
                id: new_public_key,
                private_key,
                preshared_key,
                name: format!("BulkPeer #{}_{timestamp}", index + 1),
                allowed_ip: address,
                endpoint_allowed_ip: endpoint_allowed_ip.clone(),
                dns: dns.clone(),
                mtu: mtu as i32,
                keepalive: keepalive as i32,
                remote_endpoint: defaults.remote_endpoint.clone(),
                wgtcptunnel_enabled: wgtcptunnel,
                ..Peer::default()
            };
            let (v4, v6): (Vec<String>, Vec<String>) = peer
                .allowed_ip
                .split(',')
                .map(|ip| ip.to_string())
                .partition(|ip| !ip.contains(':'));
            peer.address_v4 = (!v4.is_empty()).then(|| v4.join(","));
            peer.address_v6 = (!v6.is_empty()).then(|| v6.join(","));
            created.push(peer);
        }
        let repository = PeerRepository::new(&state.store, &config.name);
        for peer in &created {
            repository.save(peer).await?;
        }
        for peer in &created {
            if let Some(existing) = config.peers.iter_mut().find(|item| item.id == peer.id) {
                *existing = peer.clone();
            } else {
                config.peers.push(peer.clone());
            }
        }
        persist_config(&state, config.clone())?;
        for peer in &created {
            set_live_peer(&state, &config.name, peer);
        }
        return Ok(Json(ApiResponse::ok_message(
            format!("Successfully added {} peers", created.len()),
            Value::Null,
        )));
    }

    if public_key.is_empty() || ips.is_empty() {
        return Ok(Json(fail(
            "Please provide at least public_key and allowed_ips",
        )));
    }
    if config.peers.iter().any(|peer| peer.id == public_key) {
        return Ok(Json(fail("This peer already exist")));
    }
    let name = string_field(&data, "name").unwrap_or_default();
    if !name.is_empty() && config.peers.iter().any(|peer| peer.name == name) {
        return Ok(Json(fail(format!(
            "A peer with the name '{name}' already exists in this configuration"
        ))));
    }
    let available = available_addresses(&config, true);
    for ip in &ips {
        if !available.contains(ip) {
            return Ok(Json(fail(format!("This IP is not available: {ip}"))));
        }
    }
    let mut peer = Peer {
        id: public_key,
        private_key: string_field(&data, "private_key").unwrap_or_default(),
        preshared_key: string_field(&data, "preshared_key").unwrap_or_default(),
        name,
        allowed_ip: ips.join(","),
        endpoint_allowed_ip,
        dns,
        mtu: mtu as i32,
        keepalive: keepalive as i32,
        remote_endpoint: defaults.remote_endpoint,
        wgtcptunnel_enabled: wgtcptunnel,
        ..Peer::default()
    };
    let (v4, v6): (Vec<String>, Vec<String>) =
        ips.iter().cloned().partition(|ip| !ip.contains(':'));
    peer.address_v4 = (!v4.is_empty()).then(|| v4.join(","));
    peer.address_v6 = (!v6.is_empty()).then(|| v6.join(","));
    PeerRepository::new(&state.store, &config.name)
        .save(&peer)
        .await?;
    add_peer_to_config(&state, &config.name, &peer)?;
    set_live_peer(&state, &config.name, &peer);
    Ok(Json(ApiResponse::ok_message(
        "Peer added successfully",
        Value::Null,
    )))
}

pub async fn update_peer_settings(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(mut config) = state.configuration(&config_name) else {
        return Ok(Json(fail("Configuration/Peer does not exist")));
    };
    let Some(peer_id) = string_field(&data, "id").filter(|id| !id.is_empty()) else {
        return Ok(Json(fail("Configuration/Peer does not exist")));
    };
    let Some(index) = config.peers.iter().position(|peer| peer.id == peer_id) else {
        return Ok(Json(fail("Peer does not exist")));
    };
    let mut peer = config.peers[index].clone();
    let previous_allowed = peer.allowed_ip.clone();
    if let Some(name) = string_field(&data, "name") {
        peer.name = name;
    }
    if let Some(private_key) = string_field(&data, "private_key") {
        peer.private_key = private_key;
    }
    if let Some(preshared_key) = string_field(&data, "preshared_key") {
        peer.preshared_key = preshared_key;
    }
    if let Some(dns) = string_field(&data, "DNS") {
        peer.dns = dns;
    }
    if let Some(value) = string_field(&data, "allowed_ip") {
        peer.allowed_ip = value;
    }
    if let Some(value) = string_field(&data, "endpoint_allowed_ip") {
        peer.endpoint_allowed_ip = value;
    }
    if let Some(value) = int_field(&data, "mtu") {
        peer.mtu = value as i32;
    }
    if let Some(value) = int_field(&data, "keepalive") {
        peer.keepalive = value as i32;
    }
    for key in ["I1", "I2", "I3", "I4", "I5"] {
        if let Some(value) = string_field(&data, key) {
            match key {
                "I1" => peer.i1 = value,
                "I2" => peer.i2 = value,
                "I3" => peer.i3 = value,
                "I4" => peer.i4 = value,
                _ => peer.i5 = value,
            }
        }
    }
    if let Some(value) = bool_field(&data, "wgtcptunnel_enabled") {
        peer.wgtcptunnel_enabled = value;
    }
    if peer.allowed_ip != previous_allowed {
        let available = available_addresses(&config, true);
        for ip in peer.allowed_ip.split(',') {
            let ip = ip.trim();
            if !ip.is_empty() && !available.contains(&ip.to_string()) {
                return Ok(Json(fail(format!("This IP is not available: {ip}"))));
            }
        }
    }
    config.peers[index] = peer.clone();
    persist_config(&state, config.clone())?;
    let mut fields = Map::new();
    fields.insert("name".into(), json!(peer.name));
    fields.insert("private_key".into(), json!(peer.private_key));
    fields.insert("preshared_key".into(), json!(peer.preshared_key));
    fields.insert("DNS".into(), json!(peer.dns));
    fields.insert("allowed_ip".into(), json!(peer.allowed_ip));
    fields.insert(
        "endpoint_allowed_ip".into(),
        json!(peer.endpoint_allowed_ip),
    );
    fields.insert("mtu".into(), json!(peer.mtu));
    fields.insert("keepalive".into(), json!(peer.keepalive));
    fields.insert("I1".into(), json!(peer.i1));
    fields.insert("I2".into(), json!(peer.i2));
    fields.insert("I3".into(), json!(peer.i3));
    fields.insert("I4".into(), json!(peer.i4));
    fields.insert("I5".into(), json!(peer.i5));
    fields.insert(
        "wgtcptunnel_enabled".into(),
        json!(peer.wgtcptunnel_enabled),
    );
    PeerRepository::new(&state.store, &config_name)
        .update_fields(&peer.id, &fields)
        .await?;
    set_live_peer(&state, &config_name, &peer);
    Ok(Json(ApiResponse::ok(Value::Null)))
}

pub async fn reset_peer_data(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(peer_id) = string_field(&data, "id").filter(|id| !id.is_empty()) else {
        return Ok(Json(fail("Configuration/Peer does not exist")));
    };
    let Some(config) = state.configuration(&config_name) else {
        return Ok(Json(fail("Configuration/Peer does not exist")));
    };
    if !config.peers.iter().any(|peer| peer.id == peer_id) {
        return Ok(Json(fail("Configuration/Peer does not exist")));
    }
    let reset_type = string_field(&data, "type").unwrap_or_else(|| "total".to_string());
    let mut updates = Map::new();
    match reset_type.as_str() {
        "total" => {
            for key in [
                "total_data",
                "cumu_data",
                "total_receive",
                "cumu_receive",
                "total_sent",
                "cumu_sent",
            ] {
                updates.insert(key.to_string(), json!(0));
            }
        }
        "receive" => {
            updates.insert("total_receive".into(), json!(0));
            updates.insert("cumu_receive".into(), json!(0));
        }
        "sent" => {
            updates.insert("total_sent".into(), json!(0));
            updates.insert("cumu_sent".into(), json!(0));
        }
        _ => return Ok(Json(fail("Invalid reset type"))),
    }
    let updated = PeerRepository::new(&state.store, &config_name)
        .update_fields(&peer_id, &updates)
        .await?;
    Ok(Json(ApiResponse {
        status: updated,
        message: None,
        data: None,
        error: None,
    }))
}

pub async fn delete_peers(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body_peers(&data);
    let Some(mut config) = state.configuration(&config_name) else {
        return Ok(Json(fail("Configuration does not exist")));
    };
    if peers.is_empty() {
        return Ok(Json(fail("Please specify one or more peers")));
    }
    let repository = PeerRepository::new(&state.store, &config_name);
    let mut removed = 0;
    for peer_id in &peers {
        config.restricted_peers.retain(|peer| &peer.id != peer_id);
        let Some(index) = config.peers.iter().position(|peer| &peer.id == peer_id) else {
            continue;
        };
        let peer = config.peers.remove(index);
        repository.save_deleted(&peer).await?;
        repository.delete(peer_id).await?;
        remove_live_peer(&state, &config_name, peer_id);
        removed += 1;
    }
    persist_config(&state, config)?;
    Ok(Json(ok(json!({ "deleted": removed }))))
}

pub async fn restrict_peers(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body_peers(&data);
    let Some(mut config) = state.configuration(&config_name) else {
        return Ok(Json(fail("Configuration does not exist")));
    };
    if peers.is_empty() {
        return Ok(Json(fail("Please specify one or more peers")));
    }
    let repository = PeerRepository::new(&state.store, &config_name);
    let mut restricted = 0;
    for peer_id in &peers {
        let Some(index) = config.peers.iter().position(|peer| &peer.id == peer_id) else {
            continue;
        };
        let peer = config.peers.remove(index);
        if !config
            .restricted_peers
            .iter()
            .any(|item| &item.id == peer_id)
        {
            config.restricted_peers.push(peer.clone());
        }
        repository.save_restricted(&peer).await?;
        repository.delete(peer_id).await?;
        remove_live_peer(&state, &config_name, peer_id);
        restricted += 1;
    }
    persist_config(&state, config)?;
    Ok(Json(ok(json!({ "restricted": restricted }))))
}

pub async fn allow_access_peers(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let peers = body_peers(&data);
    if state.configuration(&config_name).is_none() {
        return Ok(Json(fail("Configuration does not exist")));
    }
    if peers.is_empty() {
        return Ok(Json(fail("Please specify one or more peers")));
    }
    let mut allowed = 0;
    for peer_id in &peers {
        if allow_peer(&state, &config_name, peer_id).await? {
            allowed += 1;
        }
    }
    Ok(Json(ok(json!({ "allowed": allowed }))))
}

pub async fn download_peer(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Query(query): Query<PeerQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(peer_id) = query.id else {
        return Json(fail("Peer does not exist"));
    };
    let Some(config) = state.configuration(&config_name) else {
        return Json(fail("Configuration does not exist"));
    };
    let Some(peer) = config.peers.iter().find(|peer| peer.id == peer_id) else {
        return Json(fail("Peer does not exist"));
    };
    Json(ok(peer_file(&config, peer)))
}

pub async fn download_all_peers(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
) -> Json<ApiResponse<Value>> {
    let Some(config) = state.configuration(&config_name) else {
        return Json(fail("Configuration does not exist"));
    };
    let mut peers = Vec::new();
    let mut duplicate_names: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for peer in &config.peers {
        let mut file = peer_file(&config, peer);
        let name = file
            .get("fileName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if name == format!("UntitledPeer_{config_name}") {
            let count = duplicate_names.entry(name.clone()).or_insert(0);
            file["fileName"] = Value::String(format!("{count}_{name}"));
            *count += 1;
        }
        peers.push(file);
    }
    Json(ok(Value::Array(peers)))
}

pub async fn get_available_ips(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
) -> Json<ApiResponse<Value>> {
    let Some(config) = state.configuration(&config_name) else {
        return Json(fail("Configuration does not exist"));
    };
    let available = available_addresses(&config, false);
    if available.is_empty() {
        return Json(ApiResponse {
            status: false,
            message: None,
            data: Some(Value::Null),
            error: None,
        });
    }
    Json(ok(json!(available)))
}

fn share_table() -> wiregate_store::TableSpec {
    records::share_links_table()
}

fn share_to_json(record: &Map<String, Value>) -> Value {
    json!({
        "ShareID": record.get("ShareID").cloned().unwrap_or(Value::Null),
        "Configuration": record.get("Configuration").cloned().unwrap_or(Value::Null),
        "Peer": record.get("Peer").cloned().unwrap_or(Value::Null),
        "ExpireDate": record.get("ExpireDate").cloned().unwrap_or(Value::Null),
        "SharedDate": record.get("SharedDate").cloned().unwrap_or(Value::Null),
    })
}

fn timestamp_expired(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_str) else {
        return false;
    };
    if value.trim().is_empty() {
        return false;
    }
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map(|date| date <= Utc::now().naive_utc())
        .unwrap_or(false)
}

async fn share_by_id(
    state: &AppState,
    share_id: &str,
) -> Result<Option<Map<String, Value>>, ApiError> {
    Ok(state
        .store
        .get(&share_table(), share_id)
        .await?
        .filter(|record| !timestamp_expired(record.get("ExpireDate"))))
}

pub async fn share_peer_create(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(configuration) = string_field(&data, "Configuration") else {
        return Ok(Json(fail("Please specify configuration and peers")));
    };
    let Some(peer) = string_field(&data, "Peer") else {
        return Ok(Json(fail("Please specify configuration and peers")));
    };
    let Some(expire) = string_field(&data, "ExpireDate") else {
        return Ok(Json(fail("Please specify ExpireDate")));
    };
    let existing = state
        .store
        .list(&share_table())
        .await?
        .into_iter()
        .filter(|record| {
            record.get("Configuration").and_then(Value::as_str) == Some(&configuration)
                && record.get("Peer").and_then(Value::as_str) == Some(&peer)
                && !timestamp_expired(record.get("ExpireDate"))
        })
        .collect::<Vec<_>>();
    if let Some(link) = existing.first() {
        return Ok(Json(ApiResponse::ok_message(
            "This peer is already sharing. Please view data for shared link.",
            Value::Array(vec![share_to_json(link)]),
        )));
    }
    let share_id = Uuid::new_v4().to_string();
    let mut record = Map::new();
    record.insert("ShareID".into(), json!(share_id));
    record.insert("Configuration".into(), json!(configuration));
    record.insert("Peer".into(), json!(peer));
    record.insert("ExpireDate".into(), json!(expire));
    record.insert(
        "SharedDate".into(),
        json!(Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    state.store.upsert(&share_table(), &record).await?;
    Ok(Json(ok(json!([share_to_json(&record)]))))
}

pub async fn share_peer_update(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(share_id) = string_field(&data, "ShareID") else {
        return Ok(Json(fail("Please specify ShareID")));
    };
    let Some(expire) = string_field(&data, "ExpireDate") else {
        return Ok(Json(fail("Please specify ExpireDate")));
    };
    let Some(existing) = state.store.get(&share_table(), &share_id).await? else {
        return Ok(Json(fail("ShareID does not exist")));
    };
    let mut record = existing;
    record.insert("ExpireDate".into(), json!(expire));
    state.store.upsert(&share_table(), &record).await?;
    Ok(Json(ok(json!([share_to_json(&record)]))))
}

pub async fn share_peer_get(
    State(state): State<Arc<AppState>>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Json<ApiResponse<Value>> {
    let Some(share_id) = query
        .get("ShareID")
        .or_else(|| query.get("shareid"))
        .or_else(|| query.get("shareId"))
    else {
        return Json(fail("Please provide ShareID"));
    };
    let Ok(link) = share_by_id(&state, share_id).await else {
        return Json(fail("This link is either expired or invalid"));
    };
    let Some(link) = link else {
        return Json(fail("This link is either expired or invalid"));
    };
    let configuration = link
        .get("Configuration")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let peer_id = link.get("Peer").and_then(Value::as_str).unwrap_or_default();
    let Some(config) = state.configuration(configuration) else {
        return Json(fail("The peer you're looking for does not exist"));
    };
    let Some(peer) = config.peers.iter().find(|peer| peer.id == peer_id) else {
        return Json(fail("The peer you're looking for does not exist"));
    };
    Json(ok(peer_file(&config, peer)))
}
