// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Configuration backup and restore endpoints, ported from `routes/snapshot_api.py`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Multipart, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Local;
use serde_json::{json, Map, Value};
use wiregate_domain::validate::validate_interface_name;
use wiregate_store::records::{self, ColumnKind, TableSpec};
use wiregate_system::archive;
use wiregate_system::hooks::HookKind;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

fn backup_root(state: &AppState) -> PathBuf {
    state.conf_dir().join("WGDashboard_Backup")
}

fn backup_dir(state: &AppState, name: &str) -> PathBuf {
    backup_root(state).join(name)
}

fn backup_paths(state: &AppState, name: &str, timestamp: &str) -> (PathBuf, PathBuf, PathBuf) {
    let directory = backup_dir(state, name);
    (
        directory.join(format!("{name}_{timestamp}.conf")),
        directory.join(format!("{name}_{timestamp}.redis")),
        directory.join(format!("{name}_{timestamp}_iptables.json")),
    )
}

fn table_for(name: &str, suffix: Option<&str>) -> Option<TableSpec> {
    match suffix {
        None => Some(records::peer_table(name)),
        Some("restrict_access") => Some(records::restricted_table(name)),
        Some("transfer") => Some(records::transfer_table(name)),
        Some("deleted") => Some(records::deleted_table(name)),
        _ => None,
    }
}

fn sql_literal(value: &Value, kind: ColumnKind) -> String {
    if value.is_null() {
        return "NULL".into();
    }
    match kind {
        ColumnKind::Integer | ColumnKind::Real => value
            .as_number()
            .map(ToString::to_string)
            .unwrap_or_else(|| "0".into()),
        ColumnKind::Bool => {
            let truthy = value
                .as_bool()
                .or_else(|| value.as_i64().map(|value| value != 0))
                .unwrap_or(false);
            if truthy {
                "TRUE".into()
            } else {
                "FALSE".into()
            }
        }
        ColumnKind::Text | ColumnKind::Timestamp => {
            let raw = value
                .as_str()
                .map(ToString::to_string)
                .unwrap_or_else(|| value.to_string());
            format!("'{}'", raw.replace('\'', "''"))
        }
    }
}

async fn dump_sql(state: &AppState, name: &str) -> Result<String, ApiError> {
    let mut output = String::new();
    for suffix in [
        None,
        Some("restrict_access"),
        Some("transfer"),
        Some("deleted"),
    ] {
        let Some(spec) = table_for(name, suffix) else {
            continue;
        };
        let table = match suffix {
            Some("restrict_access") => format!("{name}_restrict_access"),
            Some("transfer") => format!("{name}_transfer"),
            Some("deleted") => format!("{name}_deleted"),
            _ => name.to_string(),
        };
        for record in state.store.list(&spec).await? {
            let columns = spec
                .columns
                .iter()
                .filter(|column| record.contains_key(column.name))
                .map(|column| format!("\"{}\"", column.name))
                .collect::<Vec<_>>();
            let values = spec
                .columns
                .iter()
                .filter_map(|column| {
                    record
                        .get(column.name)
                        .map(|value| sql_literal(value, column.kind))
                })
                .collect::<Vec<_>>();
            if columns.is_empty() {
                continue;
            }
            output.push_str(&format!(
                "INSERT INTO \"{table}\" ({}) VALUES ({});\n",
                columns.join(", "),
                values.join(", ")
            ));
        }
    }
    Ok(output)
}

fn hook_json_key(kind: HookKind) -> &'static str {
    match kind {
        HookKind::PreUp => "preup_script",
        HookKind::PostUp => "postup_script",
        HookKind::PreDown => "predown_script",
        HookKind::PostDown => "postdown_script",
    }
}

async fn backup_scripts(state: &AppState, name: &str) -> Result<Option<String>, ApiError> {
    let mut scripts = Map::new();
    for kind in [
        HookKind::PreUp,
        HookKind::PostUp,
        HookKind::PreDown,
        HookKind::PostDown,
    ] {
        if let Some(content) = state.hooks.read(name, kind).await? {
            scripts.insert(hook_json_key(kind).into(), json!(content));
        }
    }
    if scripts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(
            serde_json::to_string_pretty(&Value::Object(scripts)).unwrap_or_else(|_| "{}".into()),
        ))
    }
}

async fn create_backup(state: &AppState, name: &str) -> Result<(), ApiError> {
    let timestamp = Local::now().format("%Y%m%d%H%M%S").to_string();
    let (conf, redis, iptables) = backup_paths(state, name, &timestamp);
    if let Some(parent) = conf.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let source = state.conf_dir().join(format!("{name}.conf"));
    std::fs::copy(&source, &conf).map_err(|error| {
        ApiError::Internal(format!(
            "Failed to copy configuration file to backup: {error}"
        ))
    })?;
    std::fs::write(&redis, dump_sql(state, name).await?)?;
    if let Some(scripts) = backup_scripts(state, name).await? {
        std::fs::write(&iptables, scripts)?;
    }
    Ok(())
}

fn sorted_files(directory: &Path) -> Vec<(String, std::time::SystemTime)> {
    let mut files = std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let time = entry
                        .metadata()
                        .ok()
                        .and_then(|metadata| {
                            metadata.created().or_else(|_| metadata.modified()).ok()
                        })
                        .unwrap_or(std::time::UNIX_EPOCH);
                    Some((name, time))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    files.sort_by(|left, right| right.1.cmp(&left.1));
    files
}

fn collect_backups(directory: &Path, name: &str, with_database: bool) -> Vec<Value> {
    let prefix = format!("{name}_");
    let mut backups = Vec::new();
    for (filename, _) in sorted_files(directory) {
        let Some(timestamp) = filename
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".conf"))
        else {
            continue;
        };
        if timestamp.is_empty() || timestamp.contains(std::path::MAIN_SEPARATOR) {
            continue;
        }
        let path = directory.join(&filename);
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut entry = Map::new();
        entry.insert("filename".into(), json!(filename));
        entry.insert("backupDate".into(), json!(timestamp));
        entry.insert("content".into(), json!(content));
        let redis = directory.join(format!("{name}_{timestamp}.redis"));
        if redis.exists() {
            entry.insert("database".into(), json!(true));
            if with_database {
                if let Ok(content) = std::fs::read_to_string(&redis) {
                    entry.insert("databaseContent".into(), json!(content));
                }
            }
        }
        let scripts = directory.join(format!("{name}_{timestamp}_iptables.json"));
        if scripts.exists() {
            entry.insert("iptables_scripts".into(), json!(true));
            if with_database {
                if let Ok(content) = std::fs::read_to_string(&scripts) {
                    entry.insert("iptablesContent".into(), json!(content));
                }
            }
        }
        backups.push(Value::Object(entry));
    }
    backups
}

#[derive(serde::Deserialize)]
pub struct NameQuery {
    #[serde(rename = "configurationName", alias = "configurationname")]
    pub configuration_name: Option<String>,
}

impl NameQuery {
    fn resolve(&self) -> Option<&str> {
        self.configuration_name.as_deref()
    }
}

pub async fn get_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = query.resolve() else {
        return Json(fail("Please specify configuration name"));
    };
    if state.configuration(name).is_none() {
        return Json(fail("Configuration does not exist"));
    }
    Json(ok(Value::Array(collect_backups(
        &backup_dir(&state, name),
        name,
        false,
    ))))
}

pub async fn get_all_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut existing = Map::new();
    for name in state.configuration_names() {
        let backups = collect_backups(&backup_dir(&state, &name), &name, true);
        if !backups.is_empty() {
            existing.insert(name, Value::Array(backups));
        }
    }
    let mut missing = Map::new();
    if let Ok(entries) = std::fs::read_dir(backup_root(&state)) {
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if state.configuration(&name).is_some() {
                continue;
            }
            let backups = collect_backups(&entry.path(), &name, true);
            if !backups.is_empty() {
                missing.insert(name, Value::Array(backups));
            }
        }
    }
    Json(ok(json!({
        "ExistingConfigurations": Value::Object(existing),
        "NonExistingConfigurations": Value::Object(missing),
    })))
}

pub async fn create_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<NameQuery>,
) -> Json<ApiResponse<Value>> {
    let Some(name) = query.resolve() else {
        return Json(fail("Please specify configuration name"));
    };
    if state.configuration(name).is_none() {
        return Json(fail("Configuration does not exist"));
    }
    match create_backup(&state, name).await {
        Ok(()) => Json(ok(Value::Array(collect_backups(
            &backup_dir(&state, name),
            name,
            false,
        )))),
        Err(error) => Json(fail(error.to_string())),
    }
}

#[derive(serde::Deserialize)]
pub struct BackupRequest {
    #[serde(rename = "configurationName", alias = "configurationname")]
    pub configuration_name: Option<String>,
    #[serde(rename = "backupFileName", alias = "backupfilename")]
    pub backup_file_name: Option<String>,
}

fn timestamp_of(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".conf")?;
    let (_, timestamp) = stem.rsplit_once('_')?;
    if timestamp.len() == 14 && timestamp.chars().all(|char| char.is_ascii_digit()) {
        Some(timestamp.to_string())
    } else {
        None
    }
}

pub async fn delete_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<BackupRequest>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(name) = body.configuration_name.as_deref() else {
        return Ok(Json(fail("Missing required parameters")));
    };
    let Some(file) = body.backup_file_name.as_deref() else {
        return Ok(Json(fail("Missing required parameters")));
    };
    validate_interface_name(name).map_err(ApiError::from)?;
    let Some(timestamp) = timestamp_of(file) else {
        return Ok(Json(fail("Invalid backup filename format")));
    };
    let (conf, redis, iptables) = backup_paths(&state, name, &timestamp);
    for path in [conf, redis, iptables] {
        let _ = std::fs::remove_file(path);
    }
    let directory = backup_dir(&state, name);
    if let Ok(mut entries) = std::fs::read_dir(&directory) {
        if entries.next().is_none() {
            let _ = std::fs::remove_dir(&directory);
        }
    }
    Ok(Json(ok(json!({"message": "Backup deleted successfully"}))))
}

fn parse_sql_value(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("null") {
        Value::Null
    } else if raw.eq_ignore_ascii_case("true") {
        Value::Bool(true)
    } else if raw.eq_ignore_ascii_case("false") {
        Value::Bool(false)
    } else if let Ok(number) = raw.parse::<i64>() {
        json!(number)
    } else if let Ok(number) = raw.parse::<f64>() {
        serde_json::Number::from_f64(number)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    } else {
        Value::String(raw.trim_matches('\'').replace("''", "'"))
    }
}

fn split_sql_values(raw: &str) -> Vec<&str> {
    let mut values = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' if quoted && index + 1 < bytes.len() && bytes[index + 1] == b'\'' => {
                index += 1;
            }
            b'\'' => quoted = !quoted,
            b',' if !quoted => {
                values.push(&raw[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    values.push(&raw[start..]);
    values
}

/// Parse the simple INSERT statements produced by the Python dashboard.
pub fn parse_sql_dump(content: &str) -> Vec<(String, Map<String, Value>)> {
    let mut rows = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("INSERT INTO ") else {
            continue;
        };
        let Some((table, rest)) = rest.split_once(" (") else {
            continue;
        };
        let table = table.trim().trim_matches('"').to_string();
        let Some((columns, values)) = rest.split_once(") VALUES (") else {
            continue;
        };
        let Some(values) = values.strip_suffix(");") else {
            continue;
        };
        let columns = columns
            .split(',')
            .map(|column| column.trim().trim_matches('"').to_string())
            .collect::<Vec<_>>();
        let values = split_sql_values(values);
        if columns.len() != values.len() {
            continue;
        }
        let mut row = Map::new();
        for (column, value) in columns.into_iter().zip(values) {
            row.insert(column, parse_sql_value(value));
        }
        rows.push((table, row));
    }
    rows
}

async fn restore_sql(state: &AppState, name: &str, content: &str) -> Result<bool, ApiError> {
    let rows = parse_sql_dump(content);
    let mut grouped: BTreeMap<String, Vec<Map<String, Value>>> = BTreeMap::new();
    for (table, row) in rows {
        grouped.entry(table).or_default().push(row);
    }
    for suffix in [
        None,
        Some("restrict_access"),
        Some("transfer"),
        Some("deleted"),
    ] {
        let Some(spec) = table_for(name, suffix) else {
            continue;
        };
        let table = match suffix {
            Some("restrict_access") => format!("{name}_restrict_access"),
            Some("transfer") => format!("{name}_transfer"),
            Some("deleted") => format!("{name}_deleted"),
            _ => name.to_string(),
        };
        for record in state.store.list(&spec).await? {
            if let Some(key) = record.get(spec.key) {
                let key = key
                    .as_str()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| key.to_string());
                let _ = state.store.delete(&spec, &key).await;
            }
        }
        if let Some(records) = grouped.get(&table) {
            for record in records {
                if let Err(error) = state.store.insert(&spec, record).await {
                    tracing::warn!(table = %table, %error, "skipping backup row");
                }
            }
        }
    }
    Ok(true)
}

fn hook_script_destination(state: &AppState, name: &str, kind: &str) -> PathBuf {
    let root = PathBuf::from(state.dashboard.get_string("Server", "iptable_rules_path"));
    let directory = match name {
        "ADMINS" => root.join("Admins"),
        "MEMBERS" => root.join("Members"),
        "GUESTS" => root.join("Guest"),
        "LANP2P" => root.join("LAN-only-users"),
        other => root.join(other),
    };
    directory.join(format!("{kind}.sh"))
}

async fn restore_scripts(state: &AppState, name: &str, content: &str) {
    let Ok(scripts) = serde_json::from_str::<Map<String, Value>>(content) else {
        return;
    };
    for (key, kind) in [
        ("preup_script", "preup"),
        ("postup_script", "postup"),
        ("predown_script", "predown"),
        ("postdown_script", "postdown"),
    ] {
        let Some(script) = scripts.get(key).and_then(Value::as_str) else {
            continue;
        };
        if script.is_empty() {
            continue;
        }
        let path = hook_script_destination(state, name, kind);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&path, script).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
        }
    }
}

pub async fn restore_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<BackupRequest>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(name) = body.configuration_name.as_deref() else {
        return Ok(Json(fail(
            "Configuration name and backup file name are required",
        )));
    };
    let Some(file) = body.backup_file_name.as_deref() else {
        return Ok(Json(fail(
            "Configuration name and backup file name are required",
        )));
    };
    if state.configuration(name).is_none() {
        return Ok(Json(fail("Configuration does not exist")));
    }
    let Some(timestamp) = timestamp_of(file) else {
        return Ok(Json(fail("Invalid backup filename format")));
    };
    let (conf, redis, iptables) = backup_paths(&state, name, &timestamp);
    if !conf.exists() {
        return Ok(Json(fail("Failed to restore backup")));
    }
    let _ = create_backup(&state, name).await;
    if state.wg.interface_up(name).await {
        let _ = state.wg.down(name, state.variant_for(name)).await;
    }
    let content = std::fs::read_to_string(&conf)?;
    let target = state.conf_dir().join(format!("{name}.conf"));
    std::fs::write(target, content)?;
    if let Ok(content) = std::fs::read_to_string(&redis) {
        if let Err(error) = restore_sql(&state, name, &content).await {
            tracing::warn!(%error, "failed to restore database backup");
        }
    }
    if let Ok(content) = std::fs::read_to_string(&iptables) {
        restore_scripts(&state, name, &content).await;
    }
    state.reload_configurations().await;
    let config = state.configuration(name);
    let peers = config
        .as_ref()
        .map(|config| {
            config
                .peers
                .iter()
                .map(|peer| serde_json::to_value(peer.to_dto()).unwrap_or(Value::Null))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Json(ok(json!({
        "message": "Backup restored successfully",
        "configuration": config.map(|config| {
            let mut value = serde_json::to_value(config.to_dto()).unwrap_or(Value::Null);
            if let Some(object) = value.as_object_mut() {
                object.remove("peers");
                object.remove("restricted_peers");
            }
            value
        }).unwrap_or(Value::Null),
        "peers": peers,
    }))))
}

#[derive(serde::Deserialize)]
pub struct DownloadQuery {
    #[serde(rename = "configurationName", alias = "configurationname")]
    pub configuration_name: Option<String>,
    #[serde(rename = "backupFileName", alias = "backupfilename")]
    pub backup_file_name: Option<String>,
}

pub async fn download_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Query(query): Query<DownloadQuery>,
) -> Response {
    let Some(name) = query.configuration_name.as_deref() else {
        return Json(fail("Configuration name and backup filename are required")).into_response();
    };
    let Some(file) = query.backup_file_name.as_deref() else {
        return Json(fail("Configuration name and backup filename are required")).into_response();
    };
    let Some(timestamp) = timestamp_of(file) else {
        return Json(fail("Invalid backup filename format")).into_response();
    };
    let (conf, redis, iptables) = backup_paths(&state, name, &timestamp);
    if !conf.exists() {
        return Json(fail("Backup file not found")).into_response();
    }
    let mut files = BTreeMap::new();
    if let Ok(content) = std::fs::read(&conf) {
        files.insert(
            conf.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            content,
        );
    }
    if let Ok(content) = std::fs::read(&redis) {
        files.insert(
            redis
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            content,
        );
    }
    if let Ok(content) = std::fs::read(&iptables) {
        files.insert(
            iptables
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            content.clone(),
        );
        if let Ok(scripts) = serde_json::from_slice::<Map<String, Value>>(&content) {
            for (key, kind) in [
                ("preup_script", "preup"),
                ("postup_script", "postup"),
                ("predown_script", "predown"),
                ("postdown_script", "postdown"),
            ] {
                let Some(script) = scripts.get(key).and_then(Value::as_str) else {
                    continue;
                };
                if script.is_empty() {
                    continue;
                }
                let directory = match name {
                    "ADMINS" => "iptable-rules/Admins".to_string(),
                    "MEMBERS" => "iptable-rules/Members".to_string(),
                    "GUESTS" => "iptable-rules/Guest".to_string(),
                    "LANP2P" => "iptable-rules/LAN-only-users".to_string(),
                    other => format!("iptable-rules/{other}"),
                };
                files.insert(format!("{directory}/{kind}.sh"), script.as_bytes().to_vec());
            }
        }
    }
    let version = env!("CARGO_PKG_VERSION").to_string();
    match archive::create_archive_async(files, version).await {
        Ok(created) => {
            let filename = format!("{name}_{timestamp}_complete.7z");
            let header_value =
                HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/x-7z-compressed")
                .header(header::CONTENT_DISPOSITION, header_value)
                .header("X-Archive-Checksum", created.combined_checksum)
                .body(Body::from(created.bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(error) => Json(fail(format!("Error creating backup archive: {error}"))).into_response(),
    }
}

pub async fn upload_configuration_backup(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let mut uploaded: Option<(String, Vec<u8>)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("Invalid upload: {error}")))?
    {
        let filename = field.file_name().unwrap_or_default().to_string();
        if filename.is_empty() {
            continue;
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|error| ApiError::bad_request(format!("Invalid upload: {error}")))?;
        if uploaded.is_some() {
            return Ok(Json(fail("Please upload exactly one backup archive")));
        }
        uploaded = Some((filename, bytes.to_vec()));
    }
    let Some((filename, bytes)) = uploaded else {
        return Ok(Json(fail("Please upload exactly one backup archive")));
    };
    if !filename.ends_with(".7z") {
        return Ok(Json(fail("Only .7z backup archives are allowed")));
    }
    let Some(config_name) = filename
        .strip_suffix(".7z")
        .and_then(|stem| stem.rsplit_once('_'))
        .and_then(|(name, suffix)| {
            let timestamp = suffix.strip_suffix("_complete")?;
            (timestamp.len() == 14 && timestamp.chars().all(|char| char.is_ascii_digit()))
                .then(|| name.to_string())
        })
    else {
        return Ok(Json(fail(format!(
            "Invalid backup filename format: {filename}"
        ))));
    };
    if validate_interface_name(&config_name).is_err() {
        return Ok(Json(fail(format!(
            "Invalid backup filename format: {filename}"
        ))));
    }
    let verified = archive::verify_archive_async(bytes)
        .await
        .map_err(|error| ApiError::bad_request(format!("Invalid backup archive: {error}")))?;
    let directory = backup_dir(&state, &config_name);
    std::fs::create_dir_all(&directory)?;
    let mut saved = Vec::new();
    for (name, contents) in verified.files {
        if name.starts_with("iptable-rules/") {
            continue;
        }
        let normalized = Path::new(&name);
        if normalized.is_absolute()
            || normalized
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            continue;
        }
        let target = directory.join(normalized);
        if !target.starts_with(&directory) {
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &contents)?;
        #[cfg(unix)]
        if name.ends_with(".sh") {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
        }
        saved.push(name);
    }
    Ok(Json(ok(json!({
        "message": "Backup archive verified and extracted successfully",
        "saved_files": saved,
    }))))
}
