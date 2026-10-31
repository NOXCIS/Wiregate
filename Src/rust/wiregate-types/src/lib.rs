// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Wire-compatible DTOs shared by the server, browser client, and desktop client.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The response envelope used by every WireGate API endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse<T = Value> {
    pub status: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl<T> ApiResponse<T> {
    pub fn ok(data: T) -> Self {
        Self {
            status: true,
            message: None,
            data: Some(data),
            error: None,
        }
    }

    pub fn ok_message(message: impl Into<String>, data: T) -> Self {
        Self {
            status: true,
            message: Some(message.into()),
            data: Some(data),
            error: None,
        }
    }

    pub fn fail(message: impl Into<String>) -> Self {
        Self {
            status: false,
            message: Some(message.into()),
            data: None,
            error: None,
        }
    }
}

impl ApiResponse<Value> {
    pub fn empty_ok() -> Self {
        Self {
            status: true,
            message: None,
            data: None,
            error: None,
        }
    }
}

pub type JsonResponse = ApiResponse<Value>;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct DataUsage {
    #[serde(rename = "Total", default)]
    pub total: f64,
    #[serde(rename = "Sent", default)]
    pub sent: f64,
    #[serde(rename = "Receive", default)]
    pub receive: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ConfigurationDto {
    #[serde(rename = "Status")]
    pub status: bool,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "PrivateKey")]
    pub private_key: String,
    #[serde(rename = "PublicKey")]
    pub public_key: String,
    #[serde(rename = "Address")]
    pub address: String,
    #[serde(rename = "ListenPort")]
    pub listen_port: String,
    #[serde(rename = "PreUp", default)]
    pub pre_up: String,
    #[serde(rename = "PreDown", default)]
    pub pre_down: String,
    #[serde(rename = "PostUp", default)]
    pub post_up: String,
    #[serde(rename = "PostDown", default)]
    pub post_down: String,
    #[serde(rename = "SaveConfig", default)]
    pub save_config: bool,
    #[serde(rename = "DataUsage", default)]
    pub data_usage: DataUsage,
    #[serde(rename = "ConnectedPeers", default)]
    pub connected_peers: usize,
    #[serde(rename = "TotalPeers", default)]
    pub total_peers: usize,
    #[serde(rename = "Protocol", default)]
    pub protocol: String,
    #[serde(rename = "HasTor", default)]
    pub has_tor: bool,
    #[serde(rename = "Jc", default)]
    pub jc: Option<String>,
    #[serde(rename = "Jmin", default)]
    pub jmin: Option<String>,
    #[serde(rename = "Jmax", default)]
    pub jmax: Option<String>,
    #[serde(rename = "S1", default)]
    pub s1: Option<String>,
    #[serde(rename = "S2", default)]
    pub s2: Option<String>,
    #[serde(rename = "H1", default)]
    pub h1: Option<String>,
    #[serde(rename = "H2", default)]
    pub h2: Option<String>,
    #[serde(rename = "H3", default)]
    pub h3: Option<String>,
    #[serde(rename = "H4", default)]
    pub h4: Option<String>,
    #[serde(rename = "I1", default)]
    pub i1: Option<String>,
    #[serde(rename = "I2", default)]
    pub i2: Option<String>,
    #[serde(rename = "I3", default)]
    pub i3: Option<String>,
    #[serde(rename = "I4", default)]
    pub i4: Option<String>,
    #[serde(rename = "I5", default)]
    pub i5: Option<String>,
    #[serde(rename = "CPSAdaptation", default)]
    pub cps_adaptation: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct PeerDto {
    pub id: String,
    #[serde(default)]
    pub private_key: String,
    #[serde(default)]
    pub preshared_key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub allowed_ip: String,
    #[serde(default)]
    pub endpoint_allowed_ip: String,
    #[serde(rename = "DNS", default)]
    pub dns: String,
    #[serde(default)]
    pub mtu: i32,
    #[serde(default)]
    pub keepalive: i32,
    #[serde(default)]
    pub remote_endpoint: String,
    #[serde(rename = "I1", default)]
    pub i1: String,
    #[serde(rename = "I2", default)]
    pub i2: String,
    #[serde(rename = "I3", default)]
    pub i3: String,
    #[serde(rename = "I4", default)]
    pub i4: String,
    #[serde(rename = "I5", default)]
    pub i5: String,
    #[serde(default)]
    pub wgtcptunnel_enabled: bool,
    #[serde(default)]
    pub total_receive: f64,
    #[serde(default)]
    pub total_sent: f64,
    #[serde(default)]
    pub total_data: f64,
    #[serde(default)]
    pub cumu_receive: f64,
    #[serde(default)]
    pub cumu_sent: f64,
    #[serde(default)]
    pub cumu_data: f64,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub latest_handshake: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub upload_rate_limit: i64,
    #[serde(default)]
    pub download_rate_limit: i64,
    #[serde(default)]
    pub scheduler_type: String,
    #[serde(default)]
    pub traffic: Vec<Value>,
    #[serde(default)]
    pub jobs: Vec<Value>,
    #[serde(rename = "ShareLink", default)]
    pub share_link: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobDto {
    #[serde(rename = "JobID")]
    pub job_id: String,
    #[serde(rename = "Configuration")]
    pub configuration: String,
    #[serde(rename = "Peer")]
    pub peer: String,
    #[serde(rename = "Field", default)]
    pub field: String,
    #[serde(rename = "Operator", default)]
    pub operator: String,
    #[serde(rename = "Value", default)]
    pub value: String,
    #[serde(rename = "CreationDate", default)]
    pub creation_date: String,
    #[serde(rename = "ExpireDate", default)]
    pub expire_date: String,
    #[serde(rename = "Action", default)]
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ShareLinkDto {
    #[serde(rename = "ShareID", default)]
    pub share_id: String,
    #[serde(rename = "Configuration", default)]
    pub configuration: String,
    #[serde(rename = "Peer", default)]
    pub peer: String,
    #[serde(rename = "ExpireDate", default)]
    pub expire_date: String,
    #[serde(rename = "SharedDate", default)]
    pub shared_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AuthenticateRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TotpRequest {
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AddPeerRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub allowed_ip: Option<String>,
    #[serde(default)]
    pub endpoint_allowed_ip: Option<String>,
    #[serde(default)]
    pub dns: Option<String>,
    #[serde(default)]
    pub mtu: Option<i32>,
    #[serde(default)]
    pub keepalive: Option<i32>,
    #[serde(default)]
    pub private_key: Option<String>,
    #[serde(default)]
    pub preshared_key: Option<String>,
    #[serde(rename = "I1", default)]
    pub i1: Option<String>,
    #[serde(rename = "I2", default)]
    pub i2: Option<String>,
    #[serde(rename = "I3", default)]
    pub i3: Option<String>,
    #[serde(rename = "I4", default)]
    pub i4: Option<String>,
    #[serde(rename = "I5", default)]
    pub i5: Option<String>,
    #[serde(default)]
    pub wgtcptunnel_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AddConfigurationRequest {
    #[serde(rename = "ConfigurationName", default)]
    pub configuration_name: String,
    #[serde(rename = "PrivateKey", default)]
    pub private_key: Option<String>,
    #[serde(rename = "ListenPort", default)]
    pub listen_port: Option<String>,
    #[serde(rename = "Address", default)]
    pub address: Option<String>,
    #[serde(rename = "DNS", default)]
    pub dns: Option<String>,
    #[serde(rename = "MTU", default)]
    pub mtu: Option<String>,
    #[serde(rename = "Table", default)]
    pub table: Option<String>,
    #[serde(rename = "PreUp", default)]
    pub pre_up: Option<String>,
    #[serde(rename = "PostUp", default)]
    pub post_up: Option<String>,
    #[serde(rename = "PreDown", default)]
    pub pre_down: Option<String>,
    #[serde(rename = "PostDown", default)]
    pub post_down: Option<String>,
    #[serde(rename = "Jc", default)]
    pub jc: Option<String>,
    #[serde(rename = "Jmin", default)]
    pub jmin: Option<String>,
    #[serde(rename = "Jmax", default)]
    pub jmax: Option<String>,
    #[serde(rename = "S1", default)]
    pub s1: Option<String>,
    #[serde(rename = "S2", default)]
    pub s2: Option<String>,
    #[serde(rename = "H1", default)]
    pub h1: Option<String>,
    #[serde(rename = "H2", default)]
    pub h2: Option<String>,
    #[serde(rename = "H3", default)]
    pub h3: Option<String>,
    #[serde(rename = "H4", default)]
    pub h4: Option<String>,
    #[serde(rename = "I1", default)]
    pub i1: Option<String>,
    #[serde(rename = "I2", default)]
    pub i2: Option<String>,
    #[serde(rename = "I3", default)]
    pub i3: Option<String>,
    #[serde(rename = "I4", default)]
    pub i4: Option<String>,
    #[serde(rename = "I5", default)]
    pub i5: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthDto {
    pub status: String,
    pub uptime_seconds: f64,
    pub checks: Value,
    pub timestamp: String,
}
