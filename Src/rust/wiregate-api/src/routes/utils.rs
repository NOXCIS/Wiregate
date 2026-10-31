// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Utility endpoints: ping, traceroute, changelog, and update checks.
//! Ported from `routes/utils_api.py`.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;
use wiregate_system::icmp;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::state::AppState;

const CHANGELOG_URL: &str =
    "https://raw.githubusercontent.com/NOXCIS/Wiregate/refs/heads/main/Docs/CHANGELOG.md";
const DOCKER_HUB_REPO: &str = "noxcis/wiregate";

#[derive(Debug, Clone, Default)]
struct UpdateCache {
    checked: bool,
    data: Option<Value>,
    error: Option<String>,
}

static UPDATE_CACHE: OnceLock<Mutex<UpdateCache>> = OnceLock::new();

fn update_cache() -> &'static Mutex<UpdateCache> {
    UPDATE_CACHE.get_or_init(|| Mutex::new(UpdateCache::default()))
}

fn single_host(allowed_ip: &str) -> Vec<String> {
    let mut output = Vec::new();
    for entry in allowed_ip.replace(' ', "").split(',') {
        if entry.is_empty() {
            continue;
        }
        if let Ok(network) = entry.parse::<ipnet::IpNet>() {
            if network.prefix_len() == network.max_prefix_len() {
                output.push(network.addr().to_string());
            }
        }
    }
    output
}

pub async fn get_all_peers_ip_address(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let mut configurations = Map::new();
    for name in state.configuration_names() {
        let Some(config) = state.configuration(&name) else {
            continue;
        };
        let mut peers = Map::new();
        for peer in config.peers.iter().chain(config.restricted_peers.iter()) {
            let key = if peer.name.is_empty() {
                peer.id.clone()
            } else {
                format!("{} - {}", peer.name, peer.id)
            };
            peers.insert(
                key,
                json!({
                    "allowed_ips": single_host(&peer.allowed_ip),
                    "endpoint": peer
                        .endpoint
                        .replace(' ', "")
                        .replace("(none)", ""),
                }),
            );
        }
        configurations.insert(name, Value::Object(peers));
    }
    Json(ok(Value::Object(configurations)))
}

#[derive(Debug, Deserialize)]
pub struct PingQuery {
    #[serde(rename = "ipAddress")]
    pub ip_address: Option<String>,
    #[serde(default = "default_count")]
    pub count: u8,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_count() -> u8 {
    4
}

fn validate_ip(value: &str) -> Result<IpAddr, ApiError> {
    value
        .parse()
        .map_err(|_| ApiError::bad_request("Invalid destination IP address"))
}

async fn geo_lookup(ip: &str) -> Option<Value> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .ok()?;
    client
        .get(format!("http://ip-api.com/json/{ip}?field=city"))
        .send()
        .await
        .ok()?
        .json::<Value>()
        .await
        .ok()
}

pub async fn execute_ping(
    _user: AuthUser,
    Query(query): Query<PingQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let ip_address = query
        .ip_address
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::unprocessable("Please specify an IP Address (v4/v6) and count"))?;
    let address = validate_ip(ip_address)?;
    if !(1..=20).contains(&query.count) {
        return Err(ApiError::bad_request("count must be between 1 and 20"));
    }
    let source_address = match query.source.as_deref().filter(|value| !value.is_empty()) {
        Some(source) => Some(validate_ip(source)?),
        None => None,
    };
    let outcome = icmp::ping(
        address,
        query.count,
        source_address,
        std::time::Duration::from_secs(2),
    )
    .await
    .map_err(ApiError::internal)?;
    let loss = if outcome.sent == 0 {
        0.0
    } else {
        ((outcome.sent - outcome.received) as f64 / outcome.sent as f64) * 100.0
    };
    let geo = geo_lookup(&address.to_string()).await;
    Ok(Json(ok(json!({
        "address": address.to_string(),
        "is_alive": outcome.received > 0,
        "min_rtt": outcome.min_rtt,
        "avg_rtt": outcome.avg_rtt,
        "max_rtt": outcome.max_rtt,
        "package_sent": outcome.sent,
        "package_received": outcome.received,
        "package_loss": loss,
        "geo": geo,
    }))))
}

#[derive(Debug, Deserialize)]
pub struct TracerouteQuery {
    #[serde(rename = "ipAddress")]
    pub ip_address: Option<String>,
}

pub async fn execute_traceroute(
    _user: AuthUser,
    Query(query): Query<TracerouteQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let ip_address = query
        .ip_address
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::unprocessable("Please provide ipAddress"))?;
    let address = validate_ip(ip_address)?;
    let hops = icmp::traceroute(address, 64, std::time::Duration::from_secs(1))
        .await
        .map_err(ApiError::internal)?;
    let hops: Vec<Value> = hops
        .into_iter()
        .map(|hop| match hop.address {
            Some(ip) => json!({
                "hop": hop.hop,
                "ip": ip.to_string(),
                "avg_rtt": hop.rtt_ms,
                "min_rtt": hop.rtt_ms,
                "max_rtt": hop.rtt_ms,
            }),
            None => json!({
                "hop": hop.hop, "ip": "*", "avg_rtt": "*", "min_rtt": "*", "max_rtt": "*"
            }),
        })
        .collect();
    Ok(Json(ok(Value::Array(hops))))
}

fn parse_changelog(content: &str) -> Map<String, Value> {
    let mut map: Map<String, Value> = Map::new();
    let mut current: Option<String> = None;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.ends_with(':') && !line.starts_with('-') {
            let version = line.trim_end_matches(':').trim().to_string();
            map.insert(version.clone(), Value::Array(Vec::new()));
            current = Some(version);
        } else if let Some(item) = line.strip_prefix('-') {
            if let Some(version) = current.as_ref() {
                if let Some(Value::Array(items)) = map.get_mut(version) {
                    items.push(Value::String(item.trim().to_string()));
                }
            }
        }
    }
    map
}

async fn fetch_changelog(version: &str) -> Vec<Value> {
    let Ok(response) = reqwest::Client::new()
        .get(CHANGELOG_URL)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !response.status().is_success() {
        return Vec::new();
    }
    let Ok(content) = response.text().await else {
        return Vec::new();
    };
    let map = parse_changelog(&content);
    if version == "latest" {
        return map
            .values()
            .next()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
    }
    map.get(version)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
pub struct ChangelogQuery {
    pub version: Option<String>,
}

pub async fn get_current_version_changelog(
    _user: AuthUser,
    Query(query): Query<ChangelogQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let version = query
        .version
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::unprocessable("version is required"))?;
    let changelog = fetch_changelog(&version).await;
    Ok(Json(crate::error::ok_message(
        format!("Changelog for {version}"),
        json!({ "changelog": changelog, "version": version }),
    )))
}

async fn refresh_update_cache(current_version: String) {
    let result = async {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|error| error.to_string())?;
        let response = client
            .get(format!(
                "https://hub.docker.com/v2/repositories/{DOCKER_HUB_REPO}/tags"
            ))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let payload: Value = response.json().await.map_err(|error| error.to_string())?;
        let latest = payload
            .get("results")
            .and_then(Value::as_array)
            .and_then(|results| {
                results
                    .iter()
                    .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                    .next()
            })
            .unwrap_or("latest")
            .to_string();
        let changelog = fetch_changelog(&latest).await;
        let message = if latest == current_version {
            "You're on the latest version".to_string()
        } else {
            format!("{latest} is now available for update!")
        };
        Ok::<Value, String>(json!({
            "url": format!("https://hub.docker.com/r/{DOCKER_HUB_REPO}/tags?page=1&name={latest}"),
            "changelog": changelog,
            "version": latest,
            "message": message,
        }))
    }
    .await;
    let mut cache = update_cache().lock().await;
    cache.checked = true;
    match result {
        Ok(data) => {
            cache.data = Some(data);
            cache.error = None;
        }
        Err(error) => {
            cache.error = Some(error);
            let fallback = fetch_changelog("latest").await;
            if !fallback.is_empty() {
                cache.data = Some(json!({
                    "changelog": fallback,
                    "version": "latest",
                    "message": "Update check failed, but showing latest changelog",
                }));
            }
        }
    }
}

pub async fn get_dashboard_update(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let cache = update_cache().lock().await;
    if cache.checked {
        if let Some(data) = cache.data.clone() {
            let message = data
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Update check complete")
                .to_string();
            return Json(ApiResponse {
                status: true,
                message: Some(message),
                data: Some(data),
                error: None,
            });
        }
        if let Some(error) = cache.error.clone() {
            return Json(crate::error::fail(error));
        }
    }
    drop(cache);
    let version = state.settings.dashboard_version.clone();
    tokio::spawn(async move { refresh_update_cache(version).await });
    Json(crate::error::fail(
        "Update check started - please refresh in a moment",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_hosts_only_include_host_routes() {
        assert_eq!(single_host("10.0.0.2/32, 10.0.0.0/24"), vec!["10.0.0.2"]);
        assert!(single_host("nonsense").is_empty());
    }

    #[test]
    fn changelog_parser_groups_versions() {
        let map = parse_changelog("1.0.0:\n- one\n- two\n\n0.9.0:\n- three\n");
        assert_eq!(map.get("1.0.0").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(map.get("0.9.0").unwrap().as_array().unwrap().len(), 1);
    }
}
