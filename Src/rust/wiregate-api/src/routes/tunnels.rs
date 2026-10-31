// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! TCP tunnel and Cloudflare tunnel endpoints, ported from `routes/core/tunnel.py`
//! and `routes/core/cloudflare.py`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use base64::Engine;
use chrono::Local;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use wiregate_store::records;
use wiregate_system::{TunnelConfig, TunnelStatus, TunnelSupervisor};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::settings::Settings;
use crate::state::AppState;

fn tunnel_binary() -> PathBuf {
    for candidate in [
        "/WireGate/wg-tcp-tunnel",
        "/usr/local/bin/wg-tcp-tunnel",
        "/usr/bin/wg-tcp-tunnel",
    ] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("wg-tcp-tunnel")
}

fn cloudflared_binary() -> PathBuf {
    for candidate in [
        "/WireGate/cloudflared",
        "/usr/local/bin/cloudflared",
        "/usr/bin/cloudflared",
    ] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("cloudflared")
}

fn log_dir(settings: &Settings) -> PathBuf {
    PathBuf::from(&settings.configuration_path)
        .join("db")
        .join("logs")
}

async fn route_rows(state: &AppState) -> Result<Vec<Map<String, Value>>, ApiError> {
    Ok(state.store.list(&records::wgtcptunnel_table()).await?)
}

fn row_text(row: &Map<String, Value>, key: &str) -> String {
    row.get(key)
        .map(|value| {
            value
                .as_str()
                .map(ToString::to_string)
                .unwrap_or_else(|| value.to_string())
        })
        .unwrap_or_default()
}

fn row_bool(row: &Map<String, Value>, key: &str) -> bool {
    row.get(key)
        .and_then(Value::as_bool)
        .or_else(|| row.get(key).and_then(Value::as_i64).map(|value| value != 0))
        .unwrap_or(false)
}

fn row_i64(row: &Map<String, Value>, key: &str) -> i64 {
    row.get(key)
        .and_then(Value::as_i64)
        .or_else(|| row.get(key).and_then(|value| value.as_str()?.parse().ok()))
        .unwrap_or(0)
}

async fn start_tunnel(
    state: &AppState,
    port: i64,
    udp_ports: &[i64],
    row: &Map<String, Value>,
) -> wiregate_system::Result<TunnelStatus> {
    let bind = row
        .get("bind_address")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("0.0.0.0");
    let mut config = TunnelConfig::new(format!("wgtcptunnel-{port}"), tunnel_binary())
        .arg("-T")
        .arg(format!("{bind}:{port}"))
        .log_path(log_dir(&state.settings).join(format!("wgtcptunnel-{port}.log")));
    for udp in udp_ports {
        config = config.arg("-u").arg(format!("127.0.0.1:{udp}"));
    }
    if row_bool(row, "use_websocket") {
        config = config.arg("--web-socket");
    }
    if row_bool(row, "use_tls") {
        config = config.arg("--tls");
        for (column, flag) in [
            ("tls_cert_path", "--tls-cert"),
            ("tls_key_path", "--tls-key"),
            ("tls_ca_path", "--tls-ca"),
        ] {
            if let Some(path) = row.get(column).and_then(Value::as_str) {
                if !path.is_empty() {
                    config = config.arg(flag).arg(path);
                }
            }
        }
    }
    config = config
        .env(
            "MAX_CONNECTIONS",
            row_i64(row, "max_connections").max(100).to_string(),
        )
        .env(
            "MAX_QUEUE_SIZE",
            row_i64(row, "max_queue_size").max(1000).to_string(),
        );
    let mut supervisor = TunnelSupervisor::new(config);
    supervisor.start().await?;
    Ok(supervisor.status().await)
}

async fn stop_tunnel(state: &AppState, port: i64) {
    let key = port.to_string();
    let mut guard = state.tunnels.lock().await;
    if let Some(mut supervisor) = guard.remove(&key) {
        let _ = supervisor.stop().await;
    }
}

async fn reconcile_port(state: &AppState, port: i64) -> Result<(), ApiError> {
    let rows = route_rows(state).await?;
    let matching = rows
        .iter()
        .filter(|row| row_i64(row, "tcp_port") == port)
        .collect::<Vec<_>>();
    stop_tunnel(state, port).await;
    if matching.is_empty() {
        return Ok(());
    }
    let udp = matching
        .iter()
        .map(|row| row_i64(row, "wireguard_port"))
        .collect::<Vec<_>>();
    if let Some(first) = matching.first() {
        match start_tunnel(state, port, &udp, first).await {
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(port, %error, "failed to start wg-tcp-tunnel");
            }
        }
    }
    Ok(())
}

/// Reconcile every persisted wg-tcp-tunnel route. Called periodically by the
/// server supervisor so routes survive restarts and stale supervisors are
/// replaced without waiting for an API request.
pub async fn reconcile_all_wgtcptunnel(state: &AppState) -> Result<(), ApiError> {
    let rows = route_rows(state).await?;
    let mut ports = rows
        .iter()
        .map(|row| row_i64(row, "tcp_port"))
        .filter(|port| *port > 0)
        .collect::<Vec<_>>();
    ports.sort_unstable();
    ports.dedup();
    for port in ports {
        reconcile_port(state, port).await?;
    }
    Ok(())
}

/// Start supervisors for routes that are not running and leave healthy ones
/// alone. Returns the number of routes that were (re)started.
pub async fn ensure_all_wgtcptunnel(state: &AppState) -> Result<usize, ApiError> {
    let rows = route_rows(state).await?;
    let mut ports = rows
        .iter()
        .map(|row| row_i64(row, "tcp_port"))
        .filter(|port| *port > 0)
        .collect::<Vec<_>>();
    ports.sort_unstable();
    ports.dedup();
    let mut missing = Vec::new();
    {
        let mut guard = state.tunnels.lock().await;
        for port in ports {
            let running = guard
                .get_mut(&port.to_string())
                .map(TunnelSupervisor::is_running)
                .unwrap_or(false);
            if !running {
                missing.push(port);
            }
        }
    }
    let started = missing.len();
    for port in missing {
        reconcile_port(state, port).await?;
    }
    Ok(started)
}

/// Start `cloudflared` when at least one enabled route exists, or stop it when
/// the last route disappeared.
pub async fn reconcile_all_cloudflare(state: &AppState) -> Result<(), ApiError> {
    let rows = cf_rows(state).await?;
    let enabled = rows.iter().any(|row| {
        row.get("enabled")
            .and_then(Value::as_bool)
            .or_else(|| {
                row.get("enabled")
                    .and_then(Value::as_i64)
                    .map(|value| value != 0)
            })
            .unwrap_or(false)
    });
    if !enabled {
        stop_cloudflared(state).await;
        return Ok(());
    }
    if let Some(token) = active_tunnel_token(state).await {
        ensure_cloudflared(state, &token).await?;
    }
    Ok(())
}

pub async fn enable_wgtcptunnel(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(config) = state.configuration(&config_name) else {
        return Ok(Json(fail(format!("Configuration {config_name} not found"))));
    };
    let tcp_port = body.get("tcp_port").and_then(Value::as_i64).unwrap_or(443);
    if !(1..=65535).contains(&tcp_port) {
        return Ok(Json(fail("Invalid TCP port")));
    }
    let wireguard_port = body
        .get("wireguard_port")
        .and_then(Value::as_i64)
        .or_else(|| config.listen_port.parse::<i64>().ok())
        .unwrap_or(51820);
    let table = records::wgtcptunnel_table();
    let existing = state.store.get(&table, &config_name).await?;
    let mut record = existing.clone().unwrap_or_default();
    record.insert("id".into(), json!(config_name));
    record.insert("config_name".into(), json!(config_name));
    record.insert("tcp_port".into(), json!(tcp_port));
    record.insert("wireguard_port".into(), json!(wireguard_port));
    for (key, kind) in [
        ("use_websocket", "bool"),
        ("use_tls", "bool"),
        ("max_connections", "i64"),
        ("max_queue_size", "i64"),
    ] {
        if let Some(value) = body.get(key) {
            record.insert(key.into(), value.clone());
            let _ = kind;
        }
    }
    for key in ["tls_cert_path", "tls_key_path", "tls_ca_path"] {
        if let Some(value) = body.get(key) {
            record.insert(key.into(), value.clone());
        }
    }
    if let Some(value) = body.get("bind_address") {
        record.insert("bind_address".into(), value.clone());
    }
    record
        .entry("bind_address")
        .or_insert_with(|| json!("0.0.0.0"));
    record.insert("enabled".into(), json!(true));
    record.insert(
        "updated_at".into(),
        json!(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    record
        .entry("created_at")
        .or_insert_with(|| json!(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()));
    state.store.upsert(&table, &record).await?;
    reconcile_port(&state, tcp_port).await?;
    let routes = build_routes(&state).await?;
    Ok(Json(ok(json!({
        "message": format!("wg-tcp-tunnel enabled for {config_name}"),
        "config_name": config_name,
        "tcp_port": tcp_port,
        "wireguard_port": wireguard_port,
        "routes": routes,
    }))))
}

pub async fn disable_wgtcptunnel(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let table = records::wgtcptunnel_table();
    let Some(row) = state.store.get(&table, &config_name).await? else {
        return Ok(Json(ok(json!({
            "message": "No route configured",
            "config_name": config_name,
        }))));
    };
    let port = row_i64(&row, "tcp_port");
    state.store.delete(&table, &config_name).await?;
    reconcile_port(&state, port).await?;
    Ok(Json(ok(json!({
        "message": format!("wg-tcp-tunnel disabled for {config_name}"),
        "config_name": config_name,
    }))))
}

async fn build_routes(state: &AppState) -> Result<Vec<Value>, ApiError> {
    let rows = route_rows(state).await?;
    let mut ports: HashMap<i64, Vec<String>> = HashMap::new();
    for row in &rows {
        ports
            .entry(row_i64(row, "tcp_port"))
            .or_default()
            .push(row_text(row, "config_name"));
    }
    let mut guard = state.tunnels.lock().await;
    let mut routes = Vec::new();
    for row in rows {
        let port = row_i64(&row, "tcp_port");
        let running = match guard.get_mut(&port.to_string()) {
            Some(supervisor) => supervisor.is_running(),
            None => false,
        };
        let shared = ports
            .get(&port)
            .map(|names| {
                names
                    .iter()
                    .filter(|name| name.as_str() != row_text(&row, "config_name"))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        routes.push(json!({
            "config_name": row_text(&row, "config_name"),
            "tcp_port": port,
            "wireguard_port": row_i64(&row, "wireguard_port"),
            "running": running,
            "routing_enabled": shared.is_empty() == false,
            "shared_with": shared,
            "use_websocket": row_bool(&row, "use_websocket"),
            "use_tls": row_bool(&row, "use_tls"),
        }));
    }
    Ok(routes)
}

#[derive(serde::Deserialize)]
pub struct TunnelStatusQuery {
    #[serde(rename = "configName", alias = "configname")]
    pub config_name: Option<String>,
}

pub async fn wgtcptunnel_status(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<TunnelStatusQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let routes = build_routes(&state).await?;
    if let Some(name) = query.config_name {
        let Some(route) = routes
            .iter()
            .find(|route| route.get("config_name").and_then(Value::as_str) == Some(name.as_str()))
        else {
            return Ok(Json(ok(json!({
                "running": false,
                "message": "No server configured",
            }))));
        };
        return Ok(Json(ok(route.clone())));
    }
    let running = routes
        .iter()
        .filter(|route| route.get("running").and_then(Value::as_bool) == Some(true))
        .count();
    Ok(Json(ok(json!({
        "servers": routes.iter().map(|route| {
            (route.get("config_name").and_then(Value::as_str).unwrap_or_default().to_string(), route.clone())
        }).collect::<Map<String, Value>>(),
        "count": routes.len(),
        "route_count": routes.len(),
        "running_count": running,
    }))))
}

pub async fn wgtcptunnel_routes(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    Ok(Json(ok(Value::Array(build_routes(&state).await?))))
}

// ---------------------------------------------------------------------------
// Cloudflare tunnels
// ---------------------------------------------------------------------------

fn settings_path(settings: &Settings) -> PathBuf {
    PathBuf::from(&settings.configuration_path)
        .join("db")
        .join("cloudflare_settings.json")
}

fn load_settings(settings: &Settings) -> Map<String, Value> {
    std::fs::read_to_string(settings_path(settings))
        .ok()
        .and_then(|content| serde_json::from_str::<Map<String, Value>>(&content).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings, data: &Map<String, Value>) -> Result<(), ApiError> {
    let path = settings_path(settings);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(data)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn encrypt_secret(settings: &Settings, plaintext: &str) -> Option<String> {
    if plaintext.is_empty() || settings.cf_enc_key.is_empty() {
        return None;
    }
    let digest = Sha256::digest(settings.cf_enc_key.as_bytes());
    let key = base64::engine::general_purpose::URL_SAFE.encode(digest);
    let fernet = crate::fernet::Fernet::new(&key)?;
    Some(fernet.encrypt(plaintext.as_bytes()))
}

fn decrypt_secret(settings: &Settings, ciphertext: &str) -> Option<String> {
    if ciphertext.is_empty() || settings.cf_enc_key.is_empty() {
        return None;
    }
    let digest = Sha256::digest(settings.cf_enc_key.as_bytes());
    let key = base64::engine::general_purpose::URL_SAFE.encode(digest);
    let fernet = crate::fernet::Fernet::new(&key)?;
    String::from_utf8(fernet.decrypt(ciphertext).ok()?).ok()
}

fn resolve_api_token(state: &AppState) -> Option<String> {
    let data = load_settings(&state.settings);
    if let Some(encoded) = data.get("api_token_enc").and_then(Value::as_str) {
        if let Some(token) = decrypt_secret(&state.settings, encoded) {
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    (!state.settings.cf_api_token.is_empty()).then(|| state.settings.cf_api_token.clone())
}

fn resolve_account_id(state: &AppState) -> Option<String> {
    load_settings(&state.settings)
        .get("account_id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            (!state.settings.cf_account_id.is_empty()).then(|| state.settings.cf_account_id.clone())
        })
}

fn resolve_zone(state: &AppState) -> Option<String> {
    load_settings(&state.settings)
        .get("zone")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            (!state.settings.cf_zone_id.is_empty()).then(|| state.settings.cf_zone_id.clone())
        })
}

fn masked(value: Option<&str>) -> String {
    match value {
        Some(value) if !value.is_empty() => {
            let suffix = value
                .chars()
                .rev()
                .take(4)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>();
            format!("••••{suffix}")
        }
        _ => String::new(),
    }
}

async fn cloudflare_api(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    payload: Option<Value>,
) -> Result<Value, ApiError> {
    let Some(token) = resolve_api_token(state) else {
        return Err(ApiError::bad_request(
            "No Cloudflare API token configured (CF_API_TOKEN or dashboard settings)",
        ));
    };
    let client = reqwest::Client::new();
    let method = method.clone();
    let mut request = client
        .request(
            method.clone(),
            format!("https://api.cloudflare.com/client/v4{path}"),
        )
        .bearer_auth(token);
    if let Some(payload) = payload {
        request = request.json(&payload);
    }
    let response = request.send().await.map_err(|error| {
        ApiError::bad_request(format!("Cloudflare API request failed: {error}"))
    })?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .map_err(|_| ApiError::bad_request(format!("Cloudflare API returned HTTP {status}")))?;
    if !status.is_success() || body.get("success").and_then(Value::as_bool) == Some(false) {
        let detail = body
            .get("errors")
            .and_then(Value::as_array)
            .map(|errors| {
                errors
                    .iter()
                    .map(|error| {
                        format!(
                            "{}: {}",
                            error
                                .get("code")
                                .and_then(Value::as_i64)
                                .unwrap_or_default(),
                            error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(ApiError::bad_request(format!(
            "Cloudflare API {method} {path} failed: {detail}"
        )));
    }
    Ok(body)
}

async fn cloudflare_settings_json(state: &AppState) -> Value {
    let data = load_settings(&state.settings);
    let env_token =
        (!state.settings.cf_api_token.is_empty()).then(|| state.settings.cf_api_token.as_str());
    let stored_token = masked(data.get("api_token_enc").and_then(Value::as_str));
    let api_token = if stored_token.is_empty() {
        masked(env_token)
    } else {
        stored_token
    };
    json!({
        "account_id": resolve_account_id(state),
        "zone": resolve_zone(state),
        "api_token": api_token,
        "api_token_from_env": env_token.is_some() && !data.contains_key("api_token_enc"),
        "encryption_configured": data.contains_key("api_token_enc") || env_token.is_some(),
        "tunnel_token_from_env": !state.settings.cf_tunnel_token.is_empty(),
    })
}

fn sanitize_label(name: &str) -> String {
    let mut output = String::new();
    let mut last_dash = false;
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            output.push(character);
            last_dash = false;
        } else if !last_dash {
            output.push('-');
            last_dash = true;
        }
    }
    let trimmed = output.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "wg".into()
    } else {
        trimmed
    }
}

async fn cf_rows(state: &AppState) -> Result<Vec<Map<String, Value>>, ApiError> {
    Ok(state.store.list(&records::cloudflare_table()).await?)
}

async fn save_cf_route(state: &AppState, row: &Map<String, Value>) -> Result<(), ApiError> {
    state
        .store
        .upsert(&records::cloudflare_table(), row)
        .await?;
    Ok(())
}

async fn sync_ingress(state: &AppState, tunnel_id: &str) -> Result<(), ApiError> {
    let Some(account) = resolve_account_id(state) else {
        return Ok(());
    };
    if resolve_api_token(state).is_none() {
        return Ok(());
    }
    let rows = cf_rows(state).await?;
    let mut ingress = rows
        .iter()
        .filter(|row| row_text(row, "tunnel_id") == tunnel_id)
        .filter_map(|row| {
            let hostname = row_text(row, "hostname");
            let port = row_i64(row, "service_port");
            (port > 0 && !hostname.is_empty()).then(|| {
                json!({
                    "hostname": hostname,
                    "service": format!("tcp://127.0.0.1:{port}"),
                })
            })
        })
        .collect::<Vec<_>>();
    ingress.push(json!({"service": "http_status:404"}));
    cloudflare_api(
        state,
        reqwest::Method::PUT,
        &format!("/accounts/{account}/cfd_tunnel/{tunnel_id}/configurations"),
        Some(json!({"config": {"ingress": ingress, "warp_routing": {"enabled": false}}})),
    )
    .await?;
    Ok(())
}

async fn ensure_cloudflared(state: &AppState, token: &str) -> Result<(), ApiError> {
    let key = "__shared__".to_string();
    let mut guard = state.cloudflare.lock().await;
    if let Some(supervisor) = guard.get_mut(&key) {
        if supervisor.is_running() {
            return Ok(());
        }
    }
    let config = TunnelConfig::new("cloudflared", cloudflared_binary())
        .arg("--no-autoupdate")
        .arg("tunnel")
        .arg("run")
        .env("TUNNEL_TOKEN", token)
        .log_path(
            PathBuf::from(&state.settings.configuration_path)
                .join("db")
                .join("cloudflared.log"),
        );
    let mut supervisor = TunnelSupervisor::new(config);
    supervisor
        .start()
        .await
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    guard.insert(key, supervisor);
    Ok(())
}

async fn stop_cloudflared(state: &AppState) {
    let mut guard = state.cloudflare.lock().await;
    if let Some(mut supervisor) = guard.remove("__shared__") {
        let _ = supervisor.stop().await;
    }
}

async fn active_tunnel_token(state: &AppState) -> Option<String> {
    if !state.settings.cf_tunnel_token.is_empty() {
        return Some(state.settings.cf_tunnel_token.clone());
    }
    let rows = cf_rows(state).await.ok()?;
    rows.iter()
        .find_map(|row| decrypt_secret(&state.settings, &row_text(row, "token_enc")))
}

pub async fn enable_cloudflare_tunnel(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if state.configuration(&config_name).is_none() {
        return Ok(Json(fail(format!("Configuration {config_name} not found"))));
    }
    let wg_table = records::wgtcptunnel_table();
    let wg_route = state.store.get(&wg_table, &config_name).await?;
    let Some(service_port) = body
        .get("tcp_port")
        .and_then(Value::as_i64)
        .or_else(|| wg_route.as_ref().map(|row| row_i64(row, "tcp_port")))
    else {
        return Ok(Json(fail(
            "tcp_port is required because this configuration has no wg-tcp-tunnel route yet",
        )));
    };
    let zone = body
        .get("zone")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| resolve_zone(&state));
    let hostname = body
        .get("hostname")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| {
            zone.as_ref()
                .map(|zone| format!("{}.{}", sanitize_label(&config_name), zone))
        });
    let Some(hostname) = hostname else {
        return Ok(Json(fail(
            "hostname or zone is required to expose the tunnel",
        )));
    };
    let managed = body
        .get("managed")
        .and_then(Value::as_str)
        .unwrap_or("api")
        .to_string();
    let tunnel_name = body
        .get("tunnel_name")
        .and_then(Value::as_str)
        .unwrap_or("wiregate")
        .to_string();
    let mut tunnel_token = body
        .get("tunnel_token")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| {
            (!state.settings.cf_tunnel_token.is_empty())
                .then(|| state.settings.cf_tunnel_token.clone())
        });
    let mut tunnel_id = None;
    if managed == "api" {
        let Some(account) = resolve_account_id(&state) else {
            return Ok(Json(fail(
                "API-managed mode requires CF_API_TOKEN (and CF_ACCOUNT_ID) — or use managed=token with CF_TUNNEL_TOKEN",
            )));
        };
        let tunnels = cloudflare_api(
            &state,
            reqwest::Method::GET,
            &format!("/accounts/{account}/cfd_tunnel?name={tunnel_name}"),
            None,
        )
        .await?;
        let mut id = tunnels
            .get("result")
            .and_then(Value::as_array)
            .and_then(|tunnels| tunnels.first())
            .and_then(|tunnel| tunnel.get("id"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if id.is_none() {
            let created = cloudflare_api(
                &state,
                reqwest::Method::POST,
                &format!("/accounts/{account}/cfd_tunnel"),
                Some(json!({"name": tunnel_name, "config_src": "cloudflare", "tun_type": "cfd_tunnel"})),
            )
            .await?;
            id = created
                .get("result")
                .and_then(|result| result.get("id"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
        }
        tunnel_id = id;
        let Some(id) = tunnel_id.as_deref() else {
            return Ok(Json(fail("Cloudflare API did not return a tunnel id")));
        };
        let token_body = cloudflare_api(
            &state,
            reqwest::Method::GET,
            &format!("/accounts/{account}/cfd_tunnel/{id}/token"),
            None,
        )
        .await?;
        if let Some(token) = token_body.get("result").and_then(Value::as_str) {
            tunnel_token = Some(token.to_string());
        }
    } else if tunnel_token.is_none() {
        return Ok(Json(fail(
            "token-managed mode requires a tunnel token (CF_TUNNEL_TOKEN or tunnel_token)",
        )));
    }
    let mut row = Map::new();
    row.insert("id".into(), json!(config_name));
    row.insert("config_name".into(), json!(config_name));
    row.insert("tunnel_id".into(), json!(tunnel_id));
    row.insert("tunnel_name".into(), json!(tunnel_name));
    row.insert("zone".into(), json!(zone));
    row.insert("hostname".into(), json!(hostname));
    row.insert("service_port".into(), json!(service_port));
    row.insert(
        "token_enc".into(),
        json!(tunnel_token
            .as_deref()
            .and_then(|token| encrypt_secret(&state.settings, token))),
    );
    row.insert("managed".into(), json!(managed));
    row.insert(
        "service_token_id".into(),
        body.get("service_token_id").cloned().unwrap_or(Value::Null),
    );
    row.insert("status".into(), json!("enabled"));
    row.insert("enabled".into(), json!(true));
    row.insert(
        "updated_at".into(),
        json!(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    row.insert(
        "created_at".into(),
        json!(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    save_cf_route(&state, &row).await?;
    if let Some(id) = tunnel_id.as_deref() {
        if let Err(error) = sync_ingress(&state, id).await {
            tracing::warn!(%error, "Cloudflare ingress sync failed");
        }
    }
    if let Some(token) = tunnel_token {
        if let Err(error) = ensure_cloudflared(&state, &token).await {
            tracing::warn!(%error, "cloudflared not running");
        }
    }
    Ok(Json(ok(json!({
        "message": format!("Cloudflare tunnel enabled for {config_name}"),
        "hostname": row_text(&row, "hostname"),
        "tunnel_id": row_text(&row, "tunnel_id"),
        "managed": row_text(&row, "managed"),
    }))))
}

pub async fn disable_cloudflare_tunnel(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let table = records::cloudflare_table();
    let Some(row) = state.store.get(&table, &config_name).await? else {
        return Ok(Json(ok(
            json!({"message": "No Cloudflare route configured"}),
        )));
    };
    let tunnel_id = row_text(&row, "tunnel_id");
    state.store.delete(&table, &config_name).await?;
    if !tunnel_id.is_empty() {
        if let Err(error) = sync_ingress(&state, &tunnel_id).await {
            tracing::warn!(%error, "Cloudflare ingress removal failed");
        }
    }
    if cf_rows(&state).await?.is_empty() {
        stop_cloudflared(&state).await;
    }
    Ok(Json(ok(json!({
        "message": format!("Cloudflare tunnel disabled for {config_name}"),
    }))))
}

pub async fn cloudflare_status(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let rows = cf_rows(&state).await?;
    let routes = rows
        .iter()
        .map(|row| {
            json!({
                "config_name": row_text(row, "config_name"),
                "tunnel_id": row.get("tunnel_id").cloned().unwrap_or(Value::Null),
                "tunnel_name": row.get("tunnel_name").cloned().unwrap_or(Value::Null),
                "zone": row.get("zone").cloned().unwrap_or(Value::Null),
                "hostname": row.get("hostname").cloned().unwrap_or(Value::Null),
                "service_port": row.get("service_port").cloned().unwrap_or(Value::Null),
                "managed": row.get("managed").cloned().unwrap_or(Value::Null),
                "service_token_id": row.get("service_token_id").cloned().unwrap_or(Value::Null),
                "status": row.get("status").cloned().unwrap_or(Value::Null),
            })
        })
        .collect::<Vec<_>>();
    let cloudflared = {
        let mut guard = state.cloudflare.lock().await;
        match guard.get_mut("__shared__") {
            Some(supervisor) => {
                serde_json::to_value(supervisor.status().await).unwrap_or(Value::Null)
            }
            None => json!({"running": false, "pid": null}),
        }
    };
    Ok(Json(ok(json!({
        "routes": routes,
        "route_count": rows.len(),
        "cloudflared": cloudflared,
        "api_configured": resolve_api_token(&state).is_some(),
        "account_id": resolve_account_id(&state),
        "zone": resolve_zone(&state),
    }))))
}

pub async fn get_cloudflare_settings(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    Json(ok(cloudflare_settings_json(&state).await))
}

pub async fn save_cloudflare_settings(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let mut data = load_settings(&state.settings);
    let api_token = body.get("api_token");
    match api_token {
        Some(Value::String(token)) if !token.is_empty() => {
            let Some(encrypted) = encrypt_secret(&state.settings, token) else {
                return Json(fail(
                    "Cannot store the API token: set CF_ENC_KEY in .env to enable at-rest encryption (or set CF_API_TOKEN there directly)",
                ));
            };
            data.insert("api_token_enc".into(), json!(encrypted));
        }
        Some(Value::Null) => {
            data.remove("api_token_enc");
        }
        _ => {}
    }
    for key in ["account_id", "zone"] {
        if let Some(value) = body.get(key) {
            if value.is_null() || value.as_str() == Some("") {
                data.remove(key);
            } else {
                data.insert(key.into(), value.clone());
            }
        }
    }
    if let Err(error) = save_settings(&state.settings, &data) {
        return Json(fail(error.to_string()));
    }
    Json(ok(json!({
        "message": "Cloudflare settings saved",
        "account_id": data.get("account_id").cloned().unwrap_or(Value::Null),
        "zone": data.get("zone").cloned().unwrap_or(Value::Null),
        "api_token": masked(data.get("api_token_enc").and_then(Value::as_str)),
    })))
}

pub async fn verify_cloudflare(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if resolve_api_token(&state).is_none() {
        return Ok(Json(fail(
            "No Cloudflare API token configured (CF_API_TOKEN or dashboard settings)",
        )));
    }
    let body = cloudflare_api(&state, reqwest::Method::GET, "/user/tokens/verify", None).await?;
    let mut missing = Vec::new();
    if resolve_account_id(&state).is_none() {
        missing.push("CF_ACCOUNT_ID");
    }
    if resolve_zone(&state).is_none() {
        missing.push("CF_ZONE_ID");
    }
    let message = if missing.is_empty() {
        "Cloudflare API token valid".to_string()
    } else {
        format!(
            "Cloudflare API token valid — missing: {}",
            missing.join(", ")
        )
    };
    Ok(Json(ok(json!({
        "message": message,
        "result": body.get("result").cloned().unwrap_or(Value::Null),
        "missing": missing,
    }))))
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<String, String>) {}
