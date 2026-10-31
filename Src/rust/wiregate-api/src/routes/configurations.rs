// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Configuration routes, ported from `routes/core/configurations.py`.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Any;
use wiregate_domain::config_file::{ConfigFile, Protocol, Section};
use wiregate_domain::{validate_ip_networks, validate_port, Configuration};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, fail_data, ok, ApiError};
use crate::routes::jobs::record_to_job;
use crate::state::{safe_config_path, AppState};

fn config_json(config: &Configuration) -> Value {
    serde_json::to_value(config.to_dto()).unwrap_or(Value::Null)
}

pub async fn get_configurations(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut configs = Vec::new();
    for name in state.configuration_names() {
        let Some(config) = state.configuration(&name) else {
            continue;
        };
        let mut dto = config.to_dto();
        dto.status = state.wg.interface_up(&config.name).await;
        configs.push(serde_json::to_value(dto).unwrap_or(Value::Null));
    }
    Json(ok(Value::Array(configs)))
}

pub async fn refresh_public_keys(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let names = state.configuration_names();
    let mut refreshed = 0;
    for name in names {
        let Some(config) = state.configuration(&name) else {
            continue;
        };
        let variant = state.variant_for(&name);
        if config.private_key.is_empty() {
            continue;
        }
        if let Ok(public_key) = state
            .wg
            .derive_public_key(variant, &config.private_key)
            .await
        {
            if let Some(mut updated) = state.configuration(&name) {
                updated.public_key = public_key;
                state.store_configuration(updated);
                refreshed += 1;
            }
        }
    }
    Json(ApiResponse::ok_message(
        format!("Refreshed public keys for {refreshed} configurations"),
        json!({ "refreshed_count": refreshed }),
    ))
}

pub async fn cleanup_orphaned_configurations(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    state.reload_configurations().await;
    Json(ApiResponse::ok_message(
        "Orphaned configuration cleanup completed successfully",
        Value::Null,
    ))
}

fn string_value(value: &Value, key: &str) -> String {
    value
        .get(key)
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        })
        .unwrap_or_default()
}

fn build_config_file(data: &Value) -> ConfigFile {
    let mut interface = Section::new();
    for key in [
        "PrivateKey",
        "Address",
        "ListenPort",
        "DNS",
        "MTU",
        "Table",
        "SaveConfig",
        "PreUp",
        "PostUp",
        "PreDown",
        "PostDown",
        "Jc",
        "Jmin",
        "Jmax",
        "S1",
        "S2",
        "H1",
        "H2",
        "H3",
        "H4",
        "I1",
        "I2",
        "I3",
        "I4",
        "I5",
    ] {
        if let Some(value) = data.get(key) {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Bool(value) => value.to_string(),
                Value::Number(value) => value.to_string(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            if !text.is_empty() {
                interface.set(key, text);
            }
        }
    }
    if !interface.values.contains_key("SaveConfig") {
        interface.set("SaveConfig", "true");
    }
    ConfigFile::new(interface, Vec::new())
}

async fn write_hook_scripts(
    state: &AppState,
    name: &str,
    data: &Value,
) -> Result<Vec<(String, PathBuf)>, ApiError> {
    let root = PathBuf::from(state.dashboard.get_string("Server", "iptable_rules_path")).join(name);
    let mappings = [
        ("PreUp", "preup"),
        ("PostUp", "postup"),
        ("PreDown", "predown"),
        ("PostDown", "postdown"),
    ];
    let mut paths = Vec::new();
    for (key, filename) in mappings {
        let content = string_value(data, key);
        if content.trim().is_empty() {
            continue;
        }
        tokio::fs::create_dir_all(&root).await?;
        let path = root.join(format!("{filename}.sh"));
        let body = format!("#!/bin/bash\n\n# IPTables {key} Rules for {name}\n{content}");
        tokio::fs::write(&path, body).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).await;
        }
        paths.push((key.to_string(), path));
    }
    Ok(paths)
}

pub async fn add_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Json<ApiResponse<Value>> {
    match add_configuration_inner(&state, &data).await {
        Ok(()) => Json(ApiResponse::empty_ok()),
        Err(ApiError::Http { message, data, .. }) => Json(match data {
            Some(data) => fail_data(message, data),
            None => fail(message),
        }),
        Err(error) => Json(fail(error.to_string())),
    }
}

const AWG_CONF_DIR: &str = "/etc/amnezia/amneziawg";

/// AmneziaWG's `awg-quick` resolves configs from `/etc/amnezia/amneziawg`, while
/// WireGate stores them under `wg_conf_path`. Python links the two on creation;
/// mirror that so toggling a freshly created AWG interface works immediately.
async fn ensure_awg_symlink(name: &str, target: &FsPath) {
    let directory = FsPath::new(AWG_CONF_DIR);
    if let Err(error) = tokio::fs::create_dir_all(directory).await {
        tracing::warn!(%error, "failed to create AmneziaWG config directory");
        return;
    }
    let link = directory.join(format!("{name}.conf"));
    if tokio::fs::symlink_metadata(&link).await.is_ok() {
        let _ = tokio::fs::remove_file(&link).await;
    }
    if let Err(error) = tokio::fs::symlink(target, &link).await {
        tracing::warn!(%error, path = %link.display(), "failed to create AmneziaWG symlink");
    }
}

async fn remove_awg_symlink(name: &str) {
    let link = FsPath::new(AWG_CONF_DIR).join(format!("{name}.conf"));
    if tokio::fs::symlink_metadata(&link).await.is_ok() {
        let _ = tokio::fs::remove_file(&link).await;
    }
}

async fn add_configuration_inner(state: &AppState, data: &Value) -> Result<(), ApiError> {
    // Serialize creates end-to-end: the duplicate probe below runs under a read
    // lock, so without this guard two concurrent POSTs can both pass the check
    // and insert the same name/port/address (TOCTOU).
    let _create_guard = state.create_lock.lock().await;
    for key in ["ConfigurationName", "Address", "ListenPort"] {
        if data.get(key).is_none() {
            return Err(ApiError::bad_request(
                "Please provide all required parameters.",
            ));
        }
    }
    let name = string_value(data, "ConfigurationName");
    wiregate_domain::validate::validate_interface_name(&name)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let address = string_value(data, "Address");
    if let Err(error) = validate_ip_networks(&address) {
        return Err(ApiError::bad_request(format!(
            "Invalid Address: must be valid IPv4/IPv6 CIDR notation ({error})"
        ))
        .with_data(Value::String("Address".into())));
    }
    let listen_port = string_value(data, "ListenPort");
    validate_port(&listen_port).map_err(|error| ApiError::bad_request(error.to_string()))?;

    let protocol = match string_value(data, "Protocol").to_ascii_lowercase().as_str() {
        "awg" | "amneziawg" => Protocol::AmneziaWg,
        _ => {
            if ["Jc", "Jmin", "Jmax", "S1", "S2"]
                .iter()
                .any(|key| !string_value(data, key).is_empty())
            {
                Protocol::AmneziaWg
            } else {
                Protocol::WireGuard
            }
        }
    };
    let variant = match protocol {
        Protocol::AmneziaWg => wiregate_system::WgVariant::Awg,
        Protocol::WireGuard => wiregate_system::WgVariant::Wg,
    };

    let directory = state.conf_dir();
    tokio::fs::create_dir_all(&directory).await?;
    let config_path = safe_config_path(&directory, &name)
        .ok_or_else(|| ApiError::bad_request("Invalid configuration name"))?;

    let mut private_key = string_value(data, "PrivateKey");
    if private_key.trim().is_empty() {
        private_key = state
            .wg
            .generate_private_key(variant)
            .await
            .map_err(|error| {
                ApiError::internal(format!("Failed to generate private key: {error}"))
            })?;
    }

    let mut raw = build_config_file(data);
    raw.set_interface_value("PrivateKey", private_key.clone());
    raw.set_interface_value("Address", address.clone());
    raw.set_interface_value("ListenPort", listen_port.clone());

    // Duplicate checks across all loaded configurations.
    {
        let registry = state
            .configs
            .read()
            .map_err(|_| ApiError::internal("configuration lock poisoned"))?;
        if registry.contains(&name) {
            return Err(ApiError::bad_request("Configuration name already exists")
                .with_data(Value::String("ConfigurationName".into())));
        }
        for existing in registry.list() {
            if existing.listen_port == listen_port {
                return Err(ApiError::bad_request("Listen port is already in use")
                    .with_data(Value::String("ListenPort".into())));
            }
            if existing.address == address {
                return Err(ApiError::bad_request("Address is already in use")
                    .with_data(Value::String("Address".into())));
            }
        }
    }

    // The server public key is derived from PrivateKey and exposed through the
    // API only; `wg-quick` rejects it inside [Interface], so never persist it.
    match write_hook_scripts(state, &name, data).await {
        Ok(paths) => {
            for (key, path) in paths {
                raw.set_interface_value(&key, path.to_string_lossy().to_string());
            }
        }
        Err(error) => return Err(error),
    }
    raw.write_atomic(&config_path)
        .map_err(|error| ApiError::internal(format!("Failed to create configuration: {error}")))?;

    let mut config =
        Configuration::from_config_file(&name, &config_path, raw, &state.peer_defaults());
    config.public_key = state
        .wg
        .derive_public_key(variant, &private_key)
        .await
        .unwrap_or_default();
    config.status = false;
    let is_awg = config.protocol() == Protocol::AmneziaWg;
    state
        .store
        .ensure_config_schema(&name)
        .await
        .map_err(|error| {
            ApiError::internal(format!("Failed to initialize configuration: {error}"))
        })?;
    if is_awg {
        ensure_awg_symlink(&name, &config_path).await;
    }
    state.store_configuration(config);
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct ConfigurationNameQuery {
    #[serde(alias = "configurationName")]
    pub configuration_name: Option<String>,
    #[serde(alias = "configurationname")]
    pub name: Option<String>,
}

impl ConfigurationNameQuery {
    fn resolve(&self) -> Option<&str> {
        self.configuration_name.as_deref().or(self.name.as_deref())
    }
}

pub async fn toggle_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConfigurationNameQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = query.resolve() else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let Some(config) = state.configuration(name) else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let variant = state.variant_for(name);
    let result = if config.status {
        state.wg.down(name, variant).await.map(|_| false)
    } else {
        state.wg.up(name, variant).await.map(|_| true)
    };
    // `wg-quick up/down` (and the SaveConfig rewrite) runs as root, so the
    // config file can come back root-owned. Repair it immediately: a later
    // registry reload that cannot read the file must not drop the config.
    let _ = state.wg.fix_config_permissions(name).await;
    match result {
        Ok(status) => {
            let mut updated = config;
            updated.status = status;
            state.store_configuration(updated);
            Json(ApiResponse {
                status: true,
                message: None,
                data: Some(Value::Bool(status)),
                error: None,
            })
        }
        Err(error) => Json(fail(error.to_string())),
    }
}

pub async fn update_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = data.get("Name").and_then(Value::as_str) else {
        return Json(fail("Please provide Name field"));
    };
    let Some(mut config) = state.configuration(name) else {
        return Json(fail("Configuration does not exist"));
    };
    let was_running = state.wg.interface_up(name).await;
    if was_running {
        let _ = state.wg.down(name, state.variant_for(name)).await;
    }
    let editable = [
        "Address",
        "PreUp",
        "PostUp",
        "PreDown",
        "PostDown",
        "ListenPort",
        "PrivateKey",
        "I1",
        "I2",
        "I3",
        "I4",
        "I5",
    ];
    let mut changed = false;
    for key in editable {
        if let Some(value) = data.get(key) {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            if text.is_empty() && key.starts_with('I') {
                config.raw.interface.remove(key);
                match key {
                    "I1" => config.i1.clear(),
                    "I2" => config.i2.clear(),
                    "I3" => config.i3.clear(),
                    "I4" => config.i4.clear(),
                    "I5" => config.i5.clear(),
                    _ => {}
                }
                changed = true;
                continue;
            }
            if text.is_empty() {
                continue;
            }
            config.raw.set_interface_value(key, text.clone());
            match key {
                "Address" => {
                    if let Err(error) = validate_ip_networks(&text) {
                        return Json(fail(error.to_string()));
                    }
                    config.address = text;
                }
                "ListenPort" => {
                    if validate_port(&text).is_err() {
                        return Json(fail("ListenPort format is not correct"));
                    }
                    config.listen_port = text;
                }
                "PrivateKey" => {
                    config.private_key = text;
                    let _ = config.refresh_public_key();
                }
                "PreUp" => config.pre_up = text,
                "PostUp" => config.post_up = text,
                "PreDown" => config.pre_down = text,
                "PostDown" => config.post_down = text,
                "I1" => config.i1 = text,
                "I2" => config.i2 = text,
                "I3" => config.i3 = text,
                "I4" => config.i4 = text,
                "I5" => config.i5 = text,
                _ => {}
            }
            changed = true;
        }
    }
    if changed {
        if let Err(error) = config.write() {
            return Json(fail(format!("Failed to update configuration: {error}")));
        }
    }
    let mut status = false;
    if was_running {
        match state.wg.up(name, state.variant_for(name)).await {
            Ok(_) => status = true,
            Err(error) => return Json(fail(error.to_string())),
        }
    }
    config.status = status;
    let json_data = config_json(&config);
    state.store_configuration(config);
    Json(ApiResponse {
        status: true,
        message: None,
        data: Some(json_data),
        error: None,
    })
}

pub async fn get_configuration_raw_file(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConfigurationNameQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = query.resolve() else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let Some(config) = state.configuration(name) else {
        return Json(fail("Please provide a valid configuration name"));
    };
    let content = std::fs::read_to_string(&config.config_path).unwrap_or_default();
    Json(ok(json!({
        "path": config.config_path,
        "content": content,
    })))
}

pub async fn update_configuration_raw_file(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let name = data
        .get("configurationName")
        .or_else(|| data.get("Name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw = data
        .get("rawConfiguration")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(config) = state.configuration(name) else {
        return Json(fail("Please provide a valid configuration name"));
    };
    if raw.trim().is_empty() {
        return Json(fail("Please provide content"));
    }
    let parsed = match ConfigFile::parse(raw) {
        Ok(parsed) => parsed,
        Err(error) => return Json(fail(format!("Invalid configuration file: {error}"))),
    };
    if let Err(error) = wiregate_domain::validate::validate_interface_name(&config.name) {
        return Json(fail(error.to_string()));
    }
    if let Err(error) = parsed.write_atomic(&config.config_path) {
        return Json(fail(error.to_string()));
    }
    let was_running = state.wg.interface_up(name).await;
    if was_running {
        let _ = state.wg.down(name, state.variant_for(name)).await;
    }
    let mut updated = Configuration::from_config_file(
        &config.name,
        &config.config_path,
        parsed,
        &state.peer_defaults(),
    );
    updated.status = was_running && state.wg.up(name, state.variant_for(name)).await.is_ok();
    state.store_configuration(updated);
    Json(ApiResponse {
        status: true,
        message: None,
        data: None,
        error: None,
    })
}

async fn drop_configuration_tables(state: &AppState, name: &str) -> Result<(), ApiError> {
    for table in [
        name.to_string(),
        format!("{name}_restrict_access"),
        format!("{name}_deleted"),
        format!("{name}_transfer"),
        format!("{name}_cps_metrics"),
    ] {
        let ident = wiregate_store::records::quote_ident(&table)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let sql = format!("DROP TABLE IF EXISTS {ident}");
        sqlx::query::<Any>(&sql)
            .execute(state.store.pool())
            .await
            .map_err(|error| ApiError::internal(error.to_string()))?;
    }
    Ok(())
}

pub async fn delete_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = data
        .get("Name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    else {
        return Json(fail(
            "Please provide the configuration name you want to delete",
        ));
    };
    let Some(config) = state.configuration(name) else {
        return Json(fail(
            "Please provide the configuration name you want to delete",
        ));
    };
    if config.status {
        let _ = state.wg.down(name, state.variant_for(name)).await;
    }
    let scripts =
        PathBuf::from(state.dashboard.get_string("Server", "iptable_rules_path")).join(name);
    let _ = tokio::fs::remove_dir_all(&scripts).await;
    let _ = tokio::fs::remove_file(&config.config_path).await;
    remove_awg_symlink(name).await;
    if let Err(error) = drop_configuration_tables(&state, name).await {
        tracing::warn!(%error, "failed to drop configuration tables");
    }
    // Peer schedule jobs are owned by the configuration; drop them with it.
    let jobs_table = wiregate_store::records::jobs_table();
    if let Ok(jobs) = state.store.list(&jobs_table).await {
        for job in jobs {
            if job.get("Configuration").and_then(Value::as_str) != Some(name) {
                continue;
            }
            if let Some(job_id) = job.get("JobID").and_then(Value::as_str) {
                let _ = state.store.delete(&jobs_table, job_id).await;
            }
        }
    }
    state.remove_configuration(name);
    Json(ApiResponse {
        status: true,
        message: None,
        data: None,
        error: None,
    })
}

pub async fn rename_configuration(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(data): Json<Value>,
) -> Json<ApiResponse<Value>> {
    let old_name = data.get("Name").and_then(Value::as_str).unwrap_or("");
    let new_name = data
        .get("NewConfigurationName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(config) = state.configuration(old_name) else {
        return Json(fail(
            "Please provide the configuration name you want to rename",
        ));
    };
    if new_name.is_empty() {
        return Json(fail(
            "Please provide the configuration name you want to rename",
        ));
    }
    if wiregate_domain::validate::validate_interface_name(new_name).is_err() {
        return Json(fail("Invalid configuration name"));
    }
    if state.configuration(new_name).is_some() {
        return Json(fail("Configuration name already exist"));
    }
    if config.status {
        let _ = state.wg.down(old_name, state.variant_for(old_name)).await;
    }
    let new_path = match safe_config_path(&state.conf_dir(), new_name) {
        Some(path) => path,
        None => return Json(fail("Invalid configuration name")),
    };
    // wg-quick rewrites configs as root:root 0600; reclaim ownership before
    // moving the file so the unprivileged server can rename and re-read it.
    let _ = state.wg.fix_config_permissions(old_name).await;
    if let Err(error) = tokio::fs::rename(&config.config_path, &new_path).await {
        return Json(fail(format!("Failed to rename configuration: {error}")));
    }

    // Rename per-configuration database tables when present.
    for suffix in [
        "",
        "_restrict_access",
        "_deleted",
        "_transfer",
        "_cps_metrics",
    ] {
        let old_table = format!("{old_name}{suffix}");
        let new_table = format!("{new_name}{suffix}");
        let exists = state.store.table_exists(&old_table).await.unwrap_or(false);
        if !exists {
            continue;
        }
        let old_ident = match wiregate_store::records::quote_ident(&old_table) {
            Ok(ident) => ident,
            Err(_) => continue,
        };
        let new_ident = match wiregate_store::records::quote_ident(&new_table) {
            Ok(ident) => ident,
            Err(_) => continue,
        };
        let sql = format!("ALTER TABLE {old_ident} RENAME TO {new_ident}");
        if let Err(error) = sqlx::query::<Any>(&sql).execute(state.store.pool()).await {
            tracing::warn!(%error, "failed to rename configuration table");
        }
    }

    let _ = tokio::fs::rename(
        PathBuf::from(state.dashboard.get_string("Server", "iptable_rules_path")).join(old_name),
        PathBuf::from(state.dashboard.get_string("Server", "iptable_rules_path")).join(new_name),
    )
    .await;

    // Peer schedule jobs reference their configuration by name; move them to
    // the renamed configuration so the scheduler keeps running them.
    let jobs_table = wiregate_store::records::jobs_table();
    if let Ok(jobs) = state.store.list(&jobs_table).await {
        for mut job in jobs {
            if job.get("Configuration").and_then(Value::as_str) != Some(old_name) {
                continue;
            }
            let Some(job_id) = job
                .get("JobID")
                .and_then(Value::as_str)
                .map(ToString::to_string)
            else {
                continue;
            };
            job.insert("id".into(), Value::String(job_id.clone()));
            job.insert("Configuration".into(), Value::String(new_name.to_string()));
            if let Err(error) = state.store.update(&jobs_table, &job_id, &job).await {
                tracing::warn!(%error, "failed to move peer job to renamed configuration");
            }
        }
    }

    state.remove_configuration(old_name);
    if let Ok(mut renamed) = Configuration::from_file(new_name, &new_path, &state.peer_defaults()) {
        renamed.status = false;
        let is_awg = renamed.protocol() == Protocol::AmneziaWg;
        if is_awg {
            remove_awg_symlink(old_name).await;
            ensure_awg_symlink(new_name, &new_path).await;
        }
        state.store_configuration(renamed);
    }
    Json(ApiResponse {
        status: true,
        message: None,
        data: None,
        error: None,
    })
}

pub async fn get_configuration_info(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConfigurationNameQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = query.resolve() else {
        return Json(fail("Please provide configuration name"));
    };
    let Some(config) = state.configuration(name) else {
        return Json(fail("Please provide configuration name"));
    };
    let mut jobs_by_peer: HashMap<String, Vec<Value>> = HashMap::new();
    if let Ok(jobs) = state
        .store
        .list(&wiregate_store::records::jobs_table())
        .await
    {
        for job in jobs {
            if job.get("Configuration").and_then(Value::as_str) != Some(config.name.as_str()) {
                continue;
            }
            if let Some(peer_id) = job.get("Peer").and_then(Value::as_str) {
                jobs_by_peer
                    .entry(peer_id.to_string())
                    .or_default()
                    .push(record_to_job(&job));
            }
        }
    }
    let decorate = |peer: &wiregate_domain::Peer| {
        let mut value = serde_json::to_value(peer.to_dto()).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "jobs".into(),
                Value::Array(jobs_by_peer.get(&peer.id).cloned().unwrap_or_default()),
            );
            object.insert("ShareLink".into(), Value::Array(Vec::new()));
        }
        value
    };
    let peers: Vec<Value> = config.peers.iter().map(decorate).collect();
    let restricted: Vec<Value> = config.restricted_peers.iter().map(decorate).collect();
    Json(ok(json!({
        "configurationInfo": config_json(&config),
        "configurationPeers": peers,
        "configurationRestrictedPeers": restricted,
    })))
}

pub async fn system_status(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let snapshot = tokio::task::spawn_blocking(move || {
        let mut metrics = state.metrics.lock().expect("metrics lock poisoned");
        metrics.snapshot()
    })
    .await;
    match snapshot {
        Ok(status) => Json(ok(serde_json::to_value(status).unwrap_or(Value::Null))),
        Err(error) => Json(fail(format!("Failed to retrieve system status: {error}"))),
    }
}

pub async fn config_status_stream(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, std::convert::Infallible>>> {
    let interval = tokio::time::interval(std::time::Duration::from_millis(1500));
    let stream = futures::stream::unfold((state, interval), |(state, mut interval)| async move {
        interval.tick().await;
        let names = state.configuration_names();
        let mut statuses = HashMap::new();
        for name in names {
            statuses.insert(name.clone(), state.wg.interface_up(&name).await);
        }
        let data = serde_json::to_string(&statuses).unwrap_or_else(|_| "{}".into());
        Some((Ok(Event::default().data(data)), (state, interval)))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
