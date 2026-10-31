// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Tor configuration, process control, bridges and logs, ported from
//! `routes/tor_api.py`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::Json;
use regex::Regex;
use serde_json::{json, Value};
use wiregate_system::{CommandRequest, CommandRunner};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

const TOR_PLUGINS: &[&str] = &["obfs4", "webtunnel", "snowflake"];
const SNOWFLAKE_BRIDGES: &[&str] = &[
    "Bridge snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478 utls-imitate=hellorandomizedalpn\n",
    "Bridge snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=www.cdn77.com,www.phpmyadmin.net ice=stun:stun.l.google.com:19302,stun:stun.antisip.com:3478 utls-imitate=hellorandomizedalpn\n",
];
const TOR_LOG_DIR: &str = "/var/log/tor";
const TORFLUX_BIN: &str = "/WireGate/torflux";

fn stage_path(state: &AppState, config_type: &str) -> PathBuf {
    if config_type == "dns" {
        PathBuf::from(&state.settings.dns_torrc_stage_path)
    } else {
        PathBuf::from(&state.settings.torrc_stage_path)
    }
}

fn published_path(state: &AppState, config_type: &str) -> PathBuf {
    if config_type == "dns" {
        PathBuf::from(&state.settings.dns_torrc_path)
    } else {
        PathBuf::from(&state.settings.torrc_path)
    }
}

fn validate_config_type(config_type: &str) -> Result<(), ApiError> {
    if config_type == "main" || config_type == "dns" {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "Invalid config type. Must be 'main' or 'dns'",
        ))
    }
}

fn read_stage(state: &AppState, config_type: &str) -> String {
    std::fs::read_to_string(stage_path(state, config_type)).unwrap_or_default()
}

async fn read_live(state: &AppState, config_type: &str) -> String {
    let published = published_path(state, config_type);
    if !published.exists() {
        return read_stage(state, config_type);
    }
    if let Ok(content) = std::fs::read_to_string(&published) {
        return content;
    }
    let runner = CommandRunner::new();
    let script = &state.settings.cat_tor_config_script;
    if Path::new(script).is_file() {
        if let Ok(output) = runner
            .run(CommandRequest::new(script).arg(config_type))
            .await
        {
            if output.success {
                return output.stdout;
            }
        }
    }
    read_stage(state, config_type)
}

async fn publish(state: &AppState, config_type: &str) -> Result<(), ApiError> {
    let script = &state.settings.publish_tor_config_script;
    if !Path::new(script).is_file() {
        return Err(ApiError::bad_request(format!(
            "Missing publish helper: {script}"
        )));
    }
    let runner = CommandRunner::new();
    let output = runner
        .run(CommandRequest::new(script).arg(config_type))
        .await
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    if !output.success {
        return Err(ApiError::bad_request(
            output
                .stderr
                .trim()
                .to_string()
                .if_empty(|| format!("publish helper failed with exit code {}", output.returncode)),
        ));
    }
    Ok(())
}

trait IfEmpty {
    fn if_empty(self, fallback: impl FnOnce() -> String) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: impl FnOnce() -> String) -> String {
        if self.is_empty() {
            fallback()
        } else {
            self
        }
    }
}

async fn save_config(
    state: &AppState,
    config_type: &str,
    content: &str,
    backup: bool,
) -> Result<(), ApiError> {
    validate_config_type(config_type)?;
    let stage = stage_path(state, config_type);
    if backup && stage.exists() {
        let _ = std::fs::copy(&stage, stage.with_extension("bak"));
    }
    if let Some(parent) = stage.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&stage, content)?;
    publish(state, config_type).await
}

async fn reload(config_type: &str) -> bool {
    validate_config_type(config_type).is_ok()
        && CommandRunner::new()
            .run(
                CommandRequest::new(TORFLUX_BIN)
                    .arg("-config")
                    .arg(config_type),
            )
            .await
            .map(|output| output.success)
            .unwrap_or(false)
}

async fn probe_control_port(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(1),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

async fn process_status() -> Value {
    json!({
        "main": probe_control_port(9051).await,
        "dns": probe_control_port(9054).await,
    })
}

fn detect_plugin(content: &str) -> String {
    if content.is_empty() {
        return "obfs4".into();
    }
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with("ClientTransportPlugin") {
            let mut parts = line.split_whitespace();
            parts.next();
            if let Some(plugin) = parts.next() {
                if TOR_PLUGINS.contains(&plugin) {
                    return plugin.to_string();
                }
            }
        }
    }
    if content.contains("webtunnel") {
        "webtunnel".into()
    } else if content.contains("snowflake") {
        "snowflake".into()
    } else {
        "obfs4".into()
    }
}

fn validate_log_name(file_name: &str) -> Result<(), ApiError> {
    if file_name.is_empty()
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
        || Path::new(file_name).is_absolute()
    {
        return Err(ApiError::bad_request(
            "Invalid log file name: path traversal detected",
        ));
    }
    Ok(())
}

fn default_log_name(config_type: &str) -> &'static str {
    if config_type == "dns" {
        "dnslog"
    } else {
        "log"
    }
}

fn list_logs(config_type: &str) -> Vec<String> {
    let mut files = Vec::new();
    let directory = Path::new(TOR_LOG_DIR);
    let main = default_log_name(config_type);
    if directory.join(main).exists() {
        files.push(main.to_string());
    }
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".log") && name != main {
                files.push(name);
            }
        }
    }
    files
}

pub async fn get_tor_config(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut configs = serde_json::Map::new();
    let mut templates = serde_json::Map::new();
    let mut plugins = serde_json::Map::new();
    for config_type in ["main", "dns"] {
        let content = read_live(&state, config_type).await;
        plugins.insert(config_type.into(), json!(detect_plugin(&content)));
        configs.insert(config_type.into(), json!(content));
        let template = read_stage(&state, config_type);
        if !template.is_empty() {
            templates.insert(config_type.into(), json!(template));
        }
    }
    Json(ok(json!({
        "configs": configs,
        "templates": templates,
        "plugins": plugins,
    })))
}

pub async fn get_tor_plugins(_user: AuthUser) -> Json<ApiResponse<Value>> {
    Json(ok(json!({"plugins": TOR_PLUGINS})))
}

pub async fn update_tor_config(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(content) = body.get("content").and_then(Value::as_str) else {
        return Json(fail("No configuration content provided"));
    };
    if content.is_empty() {
        return Json(fail("No configuration content provided"));
    }
    let config_type = body.get("type").and_then(Value::as_str).unwrap_or("main");
    if let Err(error) = validate_config_type(config_type) {
        return Json(fail(error.to_string()));
    }
    if let Err(error) = save_config(&state, config_type, content, true).await {
        return Json(fail(format!(
            "Failed to publish Tor configuration: {error}"
        )));
    }
    if !reload(config_type).await {
        return Json(fail("Failed to restart Tor process"));
    }
    Json(ok(json!({"message": "Configuration updated successfully"})))
}

pub async fn update_tor_plugin(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let config_type = body
        .get("configType")
        .and_then(Value::as_str)
        .unwrap_or("main");
    let plugin = body
        .get("plugin")
        .and_then(Value::as_str)
        .unwrap_or("obfs4");
    let use_bridges = body
        .get("useBridges")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !TOR_PLUGINS.contains(&plugin) {
        return Json(fail("Invalid plugin type"));
    }
    let live = read_live(&state, config_type).await;
    let mut lines = live
        .split_inclusive('\n')
        .filter(|line| {
            !line.starts_with("Bridge")
                && !line.starts_with("UseBridges")
                && !line.starts_with("ClientTransportPlugin")
        })
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let mut prefix = Vec::new();
    if use_bridges {
        prefix.push("UseBridges 1\n".to_string());
        if plugin == "snowflake" {
            prefix.extend(SNOWFLAKE_BRIDGES.iter().map(|line| (*line).to_string()));
        }
    }
    prefix.push(format!(
        "ClientTransportPlugin {plugin} exec /usr/local/bin/{plugin}\n"
    ));
    prefix.extend(lines.drain(..));
    let config = prefix.concat();
    if let Err(error) = save_config(&state, config_type, &config, false).await {
        return Json(fail(format!(
            "Failed to publish Tor configuration: {error}"
        )));
    }
    Json(ok(json!({
        "message": "Configuration updated successfully",
        "config": config,
    })))
}

async fn fetch_bridges(plugin: &str) -> Result<Vec<String>, ApiError> {
    let url = match plugin {
        "obfs4" => "https://bridges.torproject.org/bridges?transport=obfs4",
        "webtunnel" => "https://bridges.torproject.org/bridges?transport=webtunnel",
        _ => {
            return Err(ApiError::bad_request(
                "Invalid plugin type for bridge refresh",
            ))
        }
    };
    let text = reqwest::Client::new()
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| ApiError::bad_request(format!("Failed to refresh bridges: {error}")))?
        .text()
        .await
        .map_err(|error| ApiError::bad_request(format!("Failed to refresh bridges: {error}")))?;
    let pattern = Regex::new(&format!(r"({plugin} [^<]*)<br/>")).expect("valid bridge regex");
    Ok(pattern
        .captures_iter(&text)
        .filter_map(|capture| {
            capture
                .get(1)
                .map(|value| value.as_str().replace("&#43;", "+"))
        })
        .collect())
}

pub async fn refresh_tor_bridges(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let plugin = body
        .get("plugin")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let config_type = body
        .get("configType")
        .and_then(Value::as_str)
        .unwrap_or("main");
    if config_type != "main" && config_type != "dns" {
        return Json(fail("Invalid configType: must be 'main' or 'dns'"));
    }
    if plugin.is_empty() {
        return Json(fail("No plugin specified"));
    }
    let bridges = match fetch_bridges(plugin).await {
        Ok(bridges) => bridges,
        Err(error) => return Json(fail(error.to_string())),
    };
    if bridges.is_empty() {
        return Json(fail("No bridges found"));
    }
    let live = read_live(&state, config_type).await;
    let mut lines = live
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("Bridge"))
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if !lines.iter().any(|line| line.contains("UseBridges 1")) {
        lines.push("UseBridges 1\n".into());
    }
    for bridge in bridges {
        lines.push(format!("Bridge {bridge}\n"));
    }
    let config = lines.concat();
    if let Err(error) = save_config(&state, config_type, &config, false).await {
        return Json(fail(format!(
            "Failed to publish Tor configuration: {error}"
        )));
    }
    Json(ok(json!({
        "message": "Bridges refreshed successfully",
        "config": config,
    })))
}

pub async fn control_tor_process(
    _user: AuthUser,
    State(_state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let config_type = body
        .get("configType")
        .and_then(Value::as_str)
        .unwrap_or("main");
    if action != "start" && action != "stop" {
        return Json(fail("Invalid action. Must be 'start' or 'stop'"));
    }
    if let Err(error) = validate_config_type(config_type) {
        return Json(fail(error.to_string()));
    }
    let output = CommandRunner::new()
        .run(
            CommandRequest::new(TORFLUX_BIN)
                .arg("-config")
                .arg(config_type)
                .arg("-action")
                .arg(action),
        )
        .await;
    let running = process_status()
        .await
        .get(config_type)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let success = output
        .as_ref()
        .map(|output| output.success)
        .unwrap_or(false)
        || (action == "start" && running)
        || (action == "stop" && !running);
    if success {
        return Json(ok(json!({
            "message": format!("Tor process {}ed successfully", action),
            "action": action,
            "configType": config_type,
        })));
    }
    let stderr = output.map(|output| output.stderr).unwrap_or_default();
    Json(fail(format!("Failed to {action} Tor: {stderr}")))
}

pub async fn tor_process_status(
    _user: AuthUser,
    State(_state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    Json(ok(process_status().await))
}

#[derive(serde::Deserialize)]
pub struct TorLogQuery {
    #[serde(rename = "configType", alias = "configtype")]
    pub config_type: Option<String>,
    pub lines: Option<usize>,
    pub file: Option<String>,
}

pub async fn get_tor_log_files(
    _user: AuthUser,
    Query(query): Query<TorLogQuery>,
) -> Json<ApiResponse<Value>> {
    let config_type = query.config_type.as_deref().unwrap_or("main");
    Json(ok(json!({"files": list_logs(config_type)})))
}

pub async fn get_tor_logs(
    _user: AuthUser,
    Query(query): Query<TorLogQuery>,
) -> Json<ApiResponse<Value>> {
    let config_type = query.config_type.as_deref().unwrap_or("main");
    let lines = query.lines.unwrap_or(100).clamp(1, 5000);
    let file = query
        .file
        .filter(|file| !file.is_empty())
        .unwrap_or_else(|| default_log_name(config_type).to_string());
    if let Err(error) = validate_log_name(&file) {
        return Json(fail(error.to_string()));
    }
    let path = Path::new(TOR_LOG_DIR).join(&file);
    let content = std::fs::read_to_string(path).unwrap_or_default();
    let selected = content
        .lines()
        .rev()
        .take(lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    Json(ok(json!({"content": selected})))
}

pub async fn clear_tor_logs(_user: AuthUser, Json(body): Json<Value>) -> Json<ApiResponse<Value>> {
    let config_type = body
        .get("configType")
        .and_then(Value::as_str)
        .unwrap_or("main");
    let file = body
        .get("file")
        .and_then(Value::as_str)
        .filter(|file| !file.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| default_log_name(config_type).to_string());
    if let Err(error) = validate_log_name(&file) {
        return Json(fail(error.to_string()));
    }
    let path = Path::new(TOR_LOG_DIR).join(&file);
    if let Err(error) = std::fs::write(&path, "") {
        return Json(fail(format!("Failed to clear logs: {error}")));
    }
    Json(ok(json!({"message": "Log file cleared successfully"})))
}
