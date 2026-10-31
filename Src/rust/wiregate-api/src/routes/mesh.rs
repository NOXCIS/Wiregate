// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Mesh network topology management, ported from `routes/mesh_api.py` and
//! `modules/Mesh/MeshNetwork.py`.
//!
//! Meshes are in-memory, exactly like the Python manager. Applying a mesh only
//! supports wiring peers into existing configurations (`create_new=false`);
//! creating derived configurations is intentionally not implemented in the
//! Python dashboard either.

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;
use wiregate_domain::config_file::{ConfigFile, PeerSection, Protocol};
use wiregate_domain::{keys, Configuration};
use wiregate_system::WgVariant;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

fn now_iso() -> String {
    chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string()
}

fn protocol_str(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::AmneziaWg => "awg",
        Protocol::WireGuard => "wg",
    }
}

fn mesh_node(config: &Configuration) -> Value {
    let mut awg = Map::new();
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
            ("I1", &config.i1),
            ("I2", &config.i2),
            ("I3", &config.i3),
            ("I4", &config.i4),
            ("I5", &config.i5),
        ] {
            if !value.is_empty() {
                awg.insert(key.to_string(), Value::String(value.clone()));
            }
        }
    }
    json!({
        "id": config.name,
        "name": config.name,
        "public_key": config.public_key,
        "private_key": config.private_key,
        "address": config.address,
        "endpoint": config.name,
        "listen_port": config.listen_port.parse::<u64>().unwrap_or(51820),
        "protocol": protocol_str(config.protocol()),
        "is_external": false,
        "awg_params": awg,
    })
}

fn external_node(content: &str, name: &str) -> Option<Value> {
    let config = ConfigFile::parse(content).ok()?;
    let private_key = config.interface_value("PrivateKey");
    if private_key.is_empty() {
        return None;
    }
    let mut public_key = config.interface_value("PublicKey");
    if public_key.is_empty() {
        // External configs may contain placeholder keys; mirror the Python
        // importer and keep an empty public key instead of rejecting them.
        public_key = keys::public_key(&private_key).unwrap_or_default();
    }
    let mut awg = Map::new();
    let mut protocol = "wg";
    for key in [
        "Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4", "I1", "I2", "I3", "I4", "I5",
    ] {
        let value = config.interface_value(key);
        if !value.is_empty() {
            protocol = "awg";
            awg.insert(key.to_string(), Value::String(value));
        }
    }
    let node_name = if name.trim().is_empty() {
        format!("external_{}", &Uuid::new_v4().to_string()[..8])
    } else {
        name.replace(".conf", "")
    };
    Some(json!({
        "id": Uuid::new_v4().to_string(),
        "name": node_name,
        "public_key": public_key,
        "private_key": private_key,
        "address": config.interface_value("Address"),
        "endpoint": config.interface_value("Endpoint"),
        "listen_port": config
            .interface_value("ListenPort")
            .parse::<u64>()
            .unwrap_or(51820),
        "protocol": protocol,
        "is_external": true,
        "awg_params": awg,
    }))
}

fn allowed_host(address: &str) -> String {
    match address.trim().parse::<ipnet::IpNet>() {
        Ok(network) => format!("{}/32", network.addr()),
        Err(_) => address.to_string(),
    }
}

fn node_lookup<'a>(mesh: &'a Value, id: &str) -> Option<&'a Map<String, Value>> {
    mesh.get("nodes")?.as_object()?.get(id)?.as_object()
}

fn node_text<'a>(node: &'a Map<String, Value>, key: &str) -> &'a str {
    node.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn node_port(node: &Map<String, Value>) -> u64 {
    node.get("listen_port")
        .and_then(Value::as_u64)
        .or_else(|| {
            node.get("listen_port")
                .and_then(Value::as_str)
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(51820)
}

fn add_connection_to_mesh(
    mesh: &mut Value,
    node_a_id: &str,
    node_b_id: &str,
    preshared_key: String,
) -> Option<Value> {
    let node_a = node_lookup(mesh, node_a_id)?.clone();
    let node_b = node_lookup(mesh, node_b_id)?.clone();
    if node_a_id == node_b_id {
        return None;
    }
    let connections = mesh.get("connections")?.as_array()?;
    for connection in connections {
        let existing_a = connection.get("node_a_id").and_then(Value::as_str);
        let existing_b = connection.get("node_b_id").and_then(Value::as_str);
        if (existing_a == Some(node_a_id) && existing_b == Some(node_b_id))
            || (existing_a == Some(node_b_id) && existing_b == Some(node_a_id))
        {
            return None;
        }
    }
    let connection = json!({
        "node_a_id": node_a_id,
        "node_b_id": node_b_id,
        "preshared_key": preshared_key,
        "allowed_ips_a_to_b": allowed_host(node_text(&node_b, "address")),
        "allowed_ips_b_to_a": allowed_host(node_text(&node_a, "address")),
        "enabled": true,
    });
    mesh.get_mut("connections")?
        .as_array_mut()?
        .push(connection.clone());
    Some(connection)
}

pub async fn list_meshes(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let meshes = state.meshes.lock().await;
    let mut output: Vec<Value> = meshes
        .values()
        .map(|mesh| {
            json!({
                "id": mesh.get("id").cloned().unwrap_or(Value::Null),
                "name": mesh.get("name").cloned().unwrap_or(Value::Null),
                "node_count": mesh
                    .get("nodes")
                    .and_then(Value::as_object)
                    .map(Map::len)
                    .unwrap_or(0),
                "connection_count": mesh
                    .get("connections")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0),
                "created_at": mesh.get("created_at").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    output.sort_by(|left, right| {
        left.get("created_at")
            .and_then(Value::as_str)
            .cmp(&right.get("created_at").and_then(Value::as_str))
    });
    Json(ok(Value::Array(output)))
}

pub async fn mesh_configurations(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut configurations = Vec::new();
    for name in state.configuration_names() {
        let Some(config) = state.configuration(&name) else {
            continue;
        };
        configurations.push(json!({
            "name": name,
            "public_key": config.public_key,
            "address": config.address,
            "listen_port": config.listen_port.parse::<u64>().unwrap_or(51820),
            "protocol": protocol_str(config.protocol()),
            "status": config.status,
            "peer_count": config.peers.len(),
        }));
    }
    Json(ok(Value::Array(configurations)))
}

pub async fn create_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(config_names) = body.get("configurations").and_then(Value::as_array) else {
        return Ok(Json(crate::error::fail("Configurations must be a list")));
    };
    if config_names.len() < 2 {
        return Ok(Json(crate::error::fail(
            "At least 2 configurations are required to create a mesh",
        )));
    }
    let mut names = Vec::new();
    for name in config_names {
        let Some(name) = name.as_str().filter(|name| !name.is_empty()) else {
            return Ok(Json(crate::error::fail(
                "All configuration names must be non-empty strings",
            )));
        };
        if state.configuration(name).is_none() {
            return Ok(Json(crate::error::fail(format!(
                "Configuration '{name}' not found"
            ))));
        }
        names.push(name.to_string());
    }
    let mesh_name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let name = if mesh_name.is_empty() {
        format!("mesh_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"))
    } else {
        mesh_name
    };
    let mut nodes = Map::new();
    for config_name in &names {
        if let Some(config) = state.configuration(config_name) {
            nodes.insert(config_name.clone(), mesh_node(&config));
        }
    }
    let mesh = json!({
        "id": Uuid::new_v4().to_string(),
        "name": name,
        "created_at": now_iso(),
        "nodes": nodes,
        "connections": [],
    });
    let id = mesh["id"].as_str().unwrap_or_default().to_string();
    state.meshes.lock().await.insert(id, mesh.clone());
    Ok(Json(crate::error::ok_message(
        format!(
            "Mesh network '{}' created with {} nodes",
            mesh["name"].as_str().unwrap_or_default(),
            mesh["nodes"].as_object().map(Map::len).unwrap_or(0)
        ),
        mesh,
    )))
}

pub async fn get_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
) -> Json<ApiResponse<Value>> {
    let meshes = state.meshes.lock().await;
    match meshes.get(&mesh_id) {
        Some(mesh) => Json(ok(mesh.clone())),
        None => Json(crate::error::fail("Mesh network not found")),
    }
}

pub async fn delete_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
) -> Json<ApiResponse<Value>> {
    let removed = state.meshes.lock().await.remove(&mesh_id);
    if removed.is_some() {
        Json(crate::error::ok_message(
            "Mesh network deleted",
            Value::Null,
        ))
    } else {
        Json(crate::error::fail("Mesh network not found"))
    }
}

pub async fn add_connection(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let node_a = body
        .get("node_a_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let node_b = body
        .get("node_b_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if node_a.is_empty() || node_b.is_empty() {
        return Ok(Json(crate::error::fail(
            "Both node_a_id and node_b_id are required",
        )));
    }
    let generate = body
        .get("generate_preshared_key")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preshared = if generate {
        keys::generate_preshared_key()
    } else {
        String::new()
    };
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Ok(Json(crate::error::fail("Mesh network not found")));
    };
    match add_connection_to_mesh(mesh, &node_a, &node_b, preshared) {
        Some(connection) => Ok(Json(crate::error::ok_message(
            "Connection added",
            connection,
        ))),
        None => Ok(Json(crate::error::fail(
            "Failed to add connection (nodes may not exist or connection already exists)",
        ))),
    }
}

#[derive(Debug, Deserialize)]
pub struct ConnectionQuery {
    pub node_a_id: String,
    pub node_b_id: String,
}

pub async fn remove_connection(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Query(query): Query<ConnectionQuery>,
) -> Json<ApiResponse<Value>> {
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let Some(connections) = mesh.get_mut("connections").and_then(Value::as_array_mut) else {
        return Json(crate::error::fail("Connection not found"));
    };
    let before = connections.len();
    connections.retain(|connection| {
        let a = connection.get("node_a_id").and_then(Value::as_str);
        let b = connection.get("node_b_id").and_then(Value::as_str);
        !((a == Some(query.node_a_id.as_str()) && b == Some(query.node_b_id.as_str()))
            || (a == Some(query.node_b_id.as_str()) && b == Some(query.node_a_id.as_str())))
    });
    if connections.len() != before {
        Json(crate::error::ok_message("Connection removed", Value::Null))
    } else {
        Json(crate::error::fail("Connection not found"))
    }
}

pub async fn update_connections_bulk(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let connections = body
        .get("connections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let generate = body
        .get("generate_preshared_keys")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    if let Some(array) = mesh.get_mut("connections").and_then(Value::as_array_mut) {
        array.clear();
    }
    let mut added = 0;
    for connection in connections {
        let Some(node_a) = connection.get("node_a_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(node_b) = connection.get("node_b_id").and_then(Value::as_str) else {
            continue;
        };
        let preshared = if generate {
            keys::generate_preshared_key()
        } else {
            String::new()
        };
        if add_connection_to_mesh(mesh, node_a, node_b, preshared).is_some() {
            added += 1;
        }
    }
    Json(crate::error::ok_message(
        format!("Updated connections: {added} added"),
        mesh.clone(),
    ))
}

async fn read_upload(mut multipart: Multipart) -> Result<(String, String), ApiError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(error.to_string()))?
    {
        let file_name = field.file_name().unwrap_or("config.conf").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let content = String::from_utf8(bytes.to_vec())
            .map_err(|_| ApiError::bad_request("Configuration must be UTF-8"))?;
        return Ok((file_name, content));
    }
    Err(ApiError::bad_request("No file uploaded"))
}

fn uploaded_name(file_name: &str) -> Option<String> {
    if !file_name.ends_with(".conf") {
        return None;
    }
    Some(file_name.replace(".conf", ""))
}

pub async fn upload_external(
    _user: AuthUser,
    multipart: Multipart,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let (file_name, content) = read_upload(multipart).await?;
    let Some(config_name) = uploaded_name(&file_name) else {
        return Ok(Json(crate::error::fail("Only .conf files are allowed")));
    };
    match external_node(&content, &config_name) {
        Some(node) => Ok(Json(crate::error::ok_message(
            format!(
                "Successfully parsed external config: {}",
                node.get("name").and_then(Value::as_str).unwrap_or_default()
            ),
            node,
        ))),
        None => Ok(Json(crate::error::fail(
            "Failed to parse configuration file",
        ))),
    }
}

pub async fn add_external_to_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    multipart: Multipart,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let (file_name, content) = read_upload(multipart).await?;
    let Some(config_name) = uploaded_name(&file_name) else {
        return Ok(Json(crate::error::fail("Only .conf files are allowed")));
    };
    let Some(node) = external_node(&content, &config_name) else {
        return Ok(Json(crate::error::fail(
            "Failed to add external config to mesh",
        )));
    };
    let Some(node_id) = node
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
    else {
        return Ok(Json(crate::error::fail(
            "Failed to add external config to mesh",
        )));
    };
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Ok(Json(crate::error::fail("Mesh network not found")));
    };
    let name = node
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some(nodes) = mesh.get_mut("nodes").and_then(Value::as_object_mut) {
        nodes.insert(node_id, node);
    }
    Ok(Json(crate::error::ok_message(
        format!("Added external node: {name}"),
        mesh.clone(),
    )))
}

pub async fn add_node(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(config_name) = body.get("configuration").and_then(Value::as_str) else {
        return Json(crate::error::fail("Configuration not found"));
    };
    let Some(config) = state.configuration(config_name) else {
        return Json(crate::error::fail("Configuration not found"));
    };
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let Some(nodes) = mesh.get_mut("nodes").and_then(Value::as_object_mut) else {
        return Json(crate::error::fail("Node already exists in mesh"));
    };
    if nodes.contains_key(config_name) {
        return Json(crate::error::fail("Node already exists in mesh"));
    }
    nodes.insert(config_name.to_string(), mesh_node(&config));
    Json(crate::error::ok_message(
        format!("Node {config_name} added to mesh"),
        mesh.clone(),
    ))
}

pub async fn remove_node(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path((mesh_id, node_id)): Path<(String, String)>,
) -> Json<ApiResponse<Value>> {
    let mut meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get_mut(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let Some(nodes) = mesh.get_mut("nodes").and_then(Value::as_object_mut) else {
        return Json(crate::error::fail("Node not found in mesh"));
    };
    if nodes.remove(&node_id).is_none() {
        return Json(crate::error::fail("Node not found in mesh"));
    }
    if let Some(connections) = mesh.get_mut("connections").and_then(Value::as_array_mut) {
        connections.retain(|connection| {
            connection.get("node_a_id").and_then(Value::as_str) != Some(node_id.as_str())
                && connection.get("node_b_id").and_then(Value::as_str) != Some(node_id.as_str())
        });
    }
    Json(crate::error::ok_message(
        "Node removed from mesh",
        mesh.clone(),
    ))
}

fn networks_overlap(left: &ipnet::IpNet, right: &ipnet::IpNet) -> bool {
    left.contains(&right.addr()) || right.contains(&left.addr())
}

fn check_ip_collisions(mesh: &Value) -> Vec<Value> {
    let mut collisions = Vec::new();
    let mut seen: Vec<(String, String, ipnet::IpNet)> = Vec::new();
    let Some(nodes) = mesh.get("nodes").and_then(Value::as_object) else {
        return collisions;
    };
    for (_, node) in nodes {
        let Some(node) = node.as_object() else {
            continue;
        };
        let address = node_text(node, "address");
        if address.is_empty() {
            continue;
        }
        let Ok(interface) = address.parse::<ipnet::IpNet>() else {
            collisions.push(json!({
                "type": "invalid",
                "node": node_text(node, "name"),
                "address": address,
                "error": "Invalid address",
            }));
            continue;
        };
        for (name, existing_address, network) in &seen {
            if networks_overlap(&interface, network) {
                collisions.push(json!({
                    "type": "overlap",
                    "node_a": node_text(node, "name"),
                    "node_b": name,
                    "address_a": address,
                    "address_b": existing_address,
                }));
            }
        }
        seen.push((
            node_text(node, "name").to_string(),
            address.to_string(),
            interface,
        ));
    }
    collisions
}

fn suggest_ip(mesh: &Value, subnet: &str) -> String {
    let mut used = HashSet::new();
    if let Some(nodes) = mesh.get("nodes").and_then(Value::as_object) {
        for node in nodes.values() {
            if let Some(address) = node.get("address").and_then(Value::as_str) {
                if let Ok(interface) = address.parse::<ipnet::IpNet>() {
                    if let std::net::IpAddr::V4(address) = interface.addr() {
                        used.insert(u32::from(address));
                    }
                }
            }
        }
    }
    let Ok(network) = subnet.parse::<ipnet::Ipv4Net>() else {
        return "10.100.0.1/24".into();
    };
    // Python iterates `base_network.subnets(new_prefix=24)`, which requires a
    // base prefix shorter than or equal to /24. Anything smaller is invalid
    // and falls through to the same fallback address.
    if network.prefix_len() > 24 {
        return "10.100.0.1/24".into();
    }
    let base = u32::from(network.network());
    let blocks = 1u32 << (24 - network.prefix_len());
    for index in 0..blocks {
        let block = base + index * 256;
        if used.iter().any(|used_ip| (used_ip & !0xff) == block) {
            continue;
        }
        // First usable host of the /24 (Python's `subnet.hosts()[0]`).
        return format!("{}/24", Ipv4Addr::from(block + 1));
    }
    "10.100.0.1/24".into()
}

pub async fn preview_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
) -> Json<ApiResponse<Value>> {
    let meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let mut connections = Vec::new();
    let mut peer_entries = Vec::new();
    if let Some(items) = mesh.get("connections").and_then(Value::as_array) {
        for connection in items {
            let a_id = connection
                .get("node_a_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let b_id = connection
                .get("node_b_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(a) = node_lookup(mesh, a_id) else {
                continue;
            };
            let Some(b) = node_lookup(mesh, b_id) else {
                continue;
            };
            connections.push(json!({
                "from": node_text(a, "name"),
                "to": node_text(b, "name"),
                "enabled": connection.get("enabled").cloned().unwrap_or(Value::Bool(true)),
            }));
            let endpoint = |node: &Map<String, Value>| {
                format!("{}:{}", node_text(node, "endpoint"), node_port(node))
            };
            peer_entries.push(json!({
                "config": node_text(a, "name"),
                "peer_name": format!("mesh_{}", node_text(b, "name")),
                "public_key": node_text(b, "public_key"),
                "allowed_ips": connection.get("allowed_ips_a_to_b").cloned().unwrap_or(Value::Null),
                "endpoint": endpoint(b),
            }));
            peer_entries.push(json!({
                "config": node_text(b, "name"),
                "peer_name": format!("mesh_{}", node_text(a, "name")),
                "public_key": node_text(a, "public_key"),
                "allowed_ips": connection.get("allowed_ips_b_to_a").cloned().unwrap_or(Value::Null),
                "endpoint": endpoint(a),
            }));
        }
    }
    let warnings: Vec<Value> = check_ip_collisions(mesh)
        .into_iter()
        .map(|collision| json!({ "type": "ip_collision", "details": collision }))
        .collect();
    Json(ok(json!({
        "mesh_id": mesh.get("id").cloned().unwrap_or(Value::Null),
        "mesh_name": mesh.get("name").cloned().unwrap_or(Value::Null),
        "nodes": mesh
            .get("nodes")
            .and_then(Value::as_object)
            .map(|nodes| nodes.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default(),
        "connections": connections,
        "peer_entries": peer_entries,
        "warnings": warnings,
    })))
}

async fn apply_peer(
    state: &AppState,
    config: &Configuration,
    remote: &Map<String, Value>,
    allowed_ips: &str,
    preshared_key: &str,
    keepalive: i32,
) -> Result<&'static str, String> {
    let public_key = node_text(remote, "public_key");
    if public_key.is_empty() {
        return Err(format!(
            "no public key for mesh peer {}",
            node_text(remote, "name")
        ));
    }
    let mut parsed = ConfigFile::parse_file(&config.config_path)
        .map_err(|error| format!("failed to read configuration: {error}"))?;
    let port = node_port(remote);
    let host = std::env::var("MESH_PEER_ENDPOINT").unwrap_or_else(|_| "127.0.0.1".into());
    let endpoint = format!("{host}:{port}");
    if parsed.find_peer(public_key).is_some() {
        if config.status {
            let variant = match config.protocol() {
                Protocol::AmneziaWg => WgVariant::Awg,
                Protocol::WireGuard => WgVariant::Wg,
            };
            state
                .wg
                .sync_peer(wiregate_system::PeerSyncRequest {
                    name: &config.name,
                    variant,
                    public_key,
                    allowed_ips: &[allowed_ips.to_string()],
                    preshared_key: (!preshared_key.is_empty()).then_some(preshared_key),
                    endpoint: Some(&endpoint),
                    keepalive: Some(keepalive.max(0) as u32),
                })
                .await
                .map_err(|error| error.to_string())?;
        }
        return Ok("peer already present");
    }
    let mut section = PeerSection::new();
    section.set("PublicKey", public_key.to_string());
    if !preshared_key.is_empty() {
        section.set("PresharedKey", preshared_key.to_string());
    }
    section.set("AllowedIPs", allowed_ips.to_string());
    section.set("Endpoint", endpoint.clone());
    if keepalive > 0 {
        section.set("PersistentKeepalive", keepalive.to_string());
    }
    section
        .comments
        .push(format!("# mesh peer {}", node_text(remote, "name")));
    parsed.add_peer(section);
    parsed
        .write_atomic(&config.config_path)
        .map_err(|error| format!("failed to write configuration: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ =
            std::fs::set_permissions(&config.config_path, std::fs::Permissions::from_mode(0o600));
    }
    if config.status {
        let variant = match config.protocol() {
            Protocol::AmneziaWg => WgVariant::Awg,
            Protocol::WireGuard => WgVariant::Wg,
        };
        state
            .wg
            .sync_peer(wiregate_system::PeerSyncRequest {
                name: &config.name,
                variant,
                public_key,
                allowed_ips: &[allowed_ips.to_string()],
                preshared_key: (!preshared_key.is_empty()).then_some(preshared_key),
                endpoint: Some(&endpoint),
                keepalive: Some(keepalive.max(0) as u32),
            })
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok("peer added")
}

pub async fn apply_mesh(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let create_new = body
        .get("create_new")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let connections = mesh
        .get("connections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if connections.is_empty() {
        return Json(crate::error::fail("No connections defined in mesh"));
    }
    if create_new {
        return Json(crate::error::fail(
            "create_new mesh configurations is not implemented; use create_new=false to wire peers into existing configs",
        ));
    }
    let keepalive = state
        .dashboard
        .get_string("Peers", "peer_keep_alive")
        .parse::<i32>()
        .unwrap_or(0);
    let mut modified = Vec::new();
    let mut errors = Vec::new();
    for connection in connections {
        if !connection
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
            continue;
        }
        let a_id = connection
            .get("node_a_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let b_id = connection
            .get("node_b_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (Some(a), Some(b)) = (node_lookup(mesh, a_id), node_lookup(mesh, b_id)) else {
            continue;
        };
        let a_external = a
            .get("is_external")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let b_external = b
            .get("is_external")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let preshared = connection
            .get("preshared_key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !a_external {
            if let Some(config) = state.configuration(a_id) {
                let allowed = connection
                    .get("allowed_ips_a_to_b")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match apply_peer(&state, &config, b, allowed, preshared, keepalive).await {
                    Ok(detail) => modified.push(json!({
                        "config": a_id,
                        "action": if detail == "peer added" { "add_peer" } else { "add_peer" },
                        "peer": node_text(b, "name"),
                        "detail": detail,
                    })),
                    Err(error) => errors.push(format!(
                        "Error adding peer {} to {}: {error}",
                        node_text(b, "name"),
                        a_id
                    )),
                }
            }
        }
        if !b_external {
            if let Some(config) = state.configuration(b_id) {
                let allowed = connection
                    .get("allowed_ips_b_to_a")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match apply_peer(&state, &config, a, allowed, preshared, keepalive).await {
                    Ok(_) => modified.push(json!({
                        "config": b_id,
                        "action": "add_peer",
                        "peer": node_text(a, "name"),
                        "detail": "peer added",
                    })),
                    Err(error) => errors.push(format!(
                        "Error adding peer {} to {}: {error}",
                        node_text(a, "name"),
                        b_id
                    )),
                }
            }
        }
    }
    drop(meshes);
    state.reload_configurations().await;
    let success = errors.is_empty();
    let message = if success {
        format!("Mesh applied successfully: {} peer entries", modified.len())
    } else {
        format!("Completed with {} errors", errors.len())
    };
    let data = json!({
        "created_configs": [],
        "modified_configs": modified,
        "errors": errors,
    });
    if success {
        Json(crate::error::ok_message(message, data))
    } else {
        Json(ApiResponse {
            status: false,
            message: Some(message),
            data: Some(data),
            error: None,
        })
    }
}

pub async fn check_collisions(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
) -> Json<ApiResponse<Value>> {
    let meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    let collisions = check_ip_collisions(mesh);
    Json(ok(json!({
        "has_collisions": !collisions.is_empty(),
        "collisions": collisions,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SuggestQuery {
    #[serde(default = "default_subnet")]
    pub subnet: String,
}

fn default_subnet() -> String {
    "10.0.0.0/8".into()
}

pub async fn suggest_mesh_ip(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(mesh_id): Path<String>,
    Query(query): Query<SuggestQuery>,
) -> Json<ApiResponse<Value>> {
    let meshes = state.meshes.lock().await;
    let Some(mesh) = meshes.get(&mesh_id) else {
        return Json(crate::error::fail("Mesh network not found"));
    };
    Json(ok(json!({
        "suggested_ip": suggest_ip(mesh, &query.subnet),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_hosts_are_single_host_routes() {
        assert_eq!(allowed_host("10.0.0.5/24"), "10.0.0.5/32");
        assert_eq!(allowed_host("fd00::2/64"), "fd00::2/32");
    }

    #[test]
    fn collisions_ignore_distinct_hosts_in_same_subnet() {
        let mesh = json!({
            "nodes": {
                "a": {"name": "a", "address": "10.0.0.1/32"},
                "b": {"name": "b", "address": "10.0.0.2/32"},
            }
        });
        assert!(check_ip_collisions(&mesh).is_empty());
    }

    #[test]
    fn suggests_first_host_of_an_unused_24() {
        let mesh = json!({"nodes": {"a": {"name": "a", "address": "10.0.0.2/24"}}});
        assert_eq!(suggest_ip(&mesh, "10.0.0.0/8"), "10.0.1.1/24");
    }
}
