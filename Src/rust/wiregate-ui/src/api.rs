// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Dashboard endpoint constants shared by every page.

use serde_json::Value;
use wiregate_types::JsonResponse;

/// Turn an API envelope into its data, surfacing the server's message on
/// failure so pages can show exactly what went wrong.
pub fn envelope(envelope: JsonResponse) -> Result<Value, String> {
    if envelope.status {
        Ok(envelope.data.unwrap_or(Value::Null))
    } else {
        Err(envelope
            .message
            .or(envelope.error)
            .unwrap_or_else(|| "The server rejected the request".to_string()))
    }
}

pub const AUTHENTICATE: &str = "/api/authenticate";
pub const VALIDATE_AUTH: &str = "/api/validateAuthentication";
pub const SIGNOUT: &str = "/api/signout";
pub const RESET_MFA: &str = "/api/Reset_MFA";
pub const CSRF_TOKEN: &str = "/api/csrf-token";
pub const WELCOME_TOTP_LINK: &str = "/api/Welcome_GetTotpLink";
pub const WELCOME_VERIFY_TOTP: &str = "/api/Welcome_VerifyTotpLink";
pub const WELCOME_FINISH: &str = "/api/Welcome_Finish";
pub const DASHBOARD_CONFIG: &str = "/api/getDashboardConfiguration";
pub const UPDATE_DASHBOARD_ITEM: &str = "/api/updateDashboardConfigurationItem";
pub const DASHBOARD_THEME: &str = "/api/getDashboardTheme";
pub const DASHBOARD_UPDATE: &str = "/api/getDashboardUpdate";
pub const CHANGELOG: &str = "/api/getCurrentVersionChangelog";
pub const LOCALE: &str = "/api/locale";
pub const LOCALE_AVAILABLE: &str = "/api/locale/available";
pub const LOCALE_UPDATE: &str = "/api/locale/update";
pub const API_KEYS: &str = "/api/getDashboardAPIKeys";
pub const API_KEY_NEW: &str = "/api/newDashboardAPIKey";
pub const API_KEY_DELETE: &str = "/api/deleteDashboardAPIKey";
pub const LDAP_SETTINGS: &str = "/api/getLDAPSettings";
pub const LDAP_TEST: &str = "/api/testLDAPConnection";
pub const LDAP_SAVE: &str = "/api/saveLDAPSettings";
pub const EMAIL_READY: &str = "/api/email/ready";
pub const EMAIL_SEND: &str = "/api/email/send";
pub const EMAIL_PREVIEW: &str = "/api/email/previewBody";
pub const CONFIGURATIONS: &str = "/api/getConfigurations";
pub const CONFIG_STATUS_STREAM: &str = "/api/config-status-stream";
pub const CONFIG_INFO: &str = "/api/getWireguardConfigurationInfo";
pub const CONFIG_REALTIME: &str = "/api/getConfigurationRealtimeTraffic";
pub const CONFIG_ADD: &str = "/api/addConfiguration";
pub const CONFIG_DELETE: &str = "/api/deleteConfiguration";
pub const CONFIG_RENAME: &str = "/api/renameConfiguration";
pub const CONFIG_UPDATE: &str = "/api/updateConfiguration";
pub const CONFIG_TOGGLE: &str = "/api/toggleConfiguration";
pub const CONFIG_RAW: &str = "/api/getConfigurationRawFile";
pub const CONFIG_RAW_UPDATE: &str = "/api/updateConfigurationRawFile";
pub const PEER_SETTINGS: &str = "/api/get_peer_settings";
pub const PEER_RATE_LIMIT: &str = "/api/get_peer_rate_limit";
pub const PEER_RATE_LIMIT_SET: &str = "/api/set_peer_rate_limit";
pub const PEER_RATE_LIMIT_REMOVE: &str = "/api/remove_peer_rate_limit";
pub const PEER_SCHEDULER: &str = "/api/get_interface_scheduler";
pub const PEER_JOBS_SAVE: &str = "/api/savePeerScheduleJob";
pub const PEER_JOBS_DELETE: &str = "/api/deletePeerScheduleJob";
pub const SHARE_GET: &str = "/api/sharePeer/get";
pub const SHARE_CREATE: &str = "/api/sharePeer/create";
pub const SHARE_UPDATE: &str = "/api/sharePeer/update";
pub const BACKUPS: &str = "/api/getConfigurationBackup";
pub const BACKUP_CREATE: &str = "/api/createConfigurationBackup";
pub const BACKUP_DELETE: &str = "/api/deleteConfigurationBackup";
pub const BACKUP_RESTORE: &str = "/api/restoreConfigurationBackup";
pub const BACKUP_DOWNLOAD: &str = "/api/downloadConfigurationBackup";
pub const BACKUP_UPLOAD: &str = "/api/uploadConfigurationBackup";
pub const BACKUPS_ALL: &str = "/api/getAllConfigurationBackup";
pub const MESH_CONFIGURATIONS: &str = "/api/mesh/configurations";
pub const MESH_CREATE: &str = "/api/mesh/create";
pub const MESH_UPLOAD: &str = "/api/mesh/upload";
pub const TCP_TUNNEL_STATUS: &str = "/api/wgtcptunnel/status";
pub const TCP_TUNNEL_ROUTES: &str = "/api/wgtcptunnel/routes";
pub const CLOUDFLARE_STATUS: &str = "/api/cloudflare/tunnel/status";
pub const CLOUDFLARE_SETTINGS: &str = "/api/cloudflare/settings";
pub const CLOUDFLARE_VERIFY: &str = "/api/cloudflare/verify";
pub const TOR_CONFIG: &str = "/api/tor/config";
pub const TOR_CONFIG_UPDATE: &str = "/api/tor/config/update";
pub const TOR_PLUGINS: &str = "/api/tor/plugins";
pub const TOR_PLUGIN_UPDATE: &str = "/api/tor/plugin/update";
pub const TOR_BRIDGES_REFRESH: &str = "/api/tor/bridges/refresh";
pub const TOR_STATUS: &str = "/api/tor/process/status";
pub const TOR_CONTROL: &str = "/api/tor/process/control";
pub const TOR_LOG_FILES: &str = "/api/tor/logs/files";
pub const TOR_LOGS: &str = "/api/tor/logs";
pub const TOR_LOGS_CLEAR: &str = "/api/tor/logs/clear";
pub const DATABASE_CONFIG: &str = "/api/database/config";
pub const DATABASE_STATS: &str = "/api/database/stats";
pub const DATABASE_TEST: &str = "/api/database/test";
pub const DATABASE_CLEAR_CACHE: &str = "/api/database/clear-cache";
pub const SYSTEM_STATUS: &str = "/api/systemStatus";
pub const PING_PEERS: &str = "/api/ping/getAllPeersIpAddress";
pub const PING_EXECUTE: &str = "/api/ping/execute";
pub const TRACEROUTE_EXECUTE: &str = "/api/traceroute/execute";
pub const CPS_PATTERNS: &str = "/api/cps-patterns";

pub fn available_ips(configuration: &str) -> String {
    format!("/api/getAvailableIPs/{configuration}")
}

pub fn add_peers(configuration: &str) -> String {
    format!("/api/addPeers/{configuration}")
}

pub fn delete_peers(configuration: &str) -> String {
    format!("/api/deletePeers/{configuration}")
}

pub fn restrict_peers(configuration: &str) -> String {
    format!("/api/restrictPeers/{configuration}")
}

pub fn allow_peers(configuration: &str) -> String {
    format!("/api/allowAccessPeers/{configuration}")
}

pub fn update_peer_settings(configuration: &str) -> String {
    format!("/api/updatePeerSettings/{configuration}")
}

pub fn reset_peer_data(configuration: &str) -> String {
    format!("/api/resetPeerData/{configuration}")
}

pub fn download_peer(configuration: &str) -> String {
    format!("/api/downloadPeer/{configuration}")
}

pub fn download_all_peers(configuration: &str) -> String {
    format!("/api/downloadAllPeers/{configuration}")
}

pub fn save_peer_job(configuration: &str, peer: &str) -> String {
    format!("/api/savePeerScheduleJob/{configuration}/{peer}")
}

pub fn delete_peer_job(configuration: &str, peer: &str) -> String {
    format!("/api/deletePeerScheduleJob/{configuration}/{peer}")
}

pub fn peer_job_logs(configuration: &str) -> String {
    format!("/api/getPeerScheduleJobLogs/{configuration}")
}

pub fn cps_patterns(protocol: &str) -> String {
    format!("/api/cps-patterns/{protocol}")
}

pub fn config_tables(table_type: &str) -> String {
    format!("/api/getConfigTables{table_type}")
}

pub fn update_config_tables(table_type: &str) -> String {
    format!("/api/updateConfigTables{table_type}")
}

pub fn mesh_connections(configuration: &str) -> String {
    format!("/api/mesh/{configuration}/connections/bulk")
}

pub fn mesh_preview(configuration: &str) -> String {
    format!("/api/mesh/{configuration}/preview")
}

pub fn mesh_apply(configuration: &str) -> String {
    format!("/api/mesh/{configuration}/apply")
}

pub fn tcp_tunnel_enable(configuration: &str) -> String {
    format!("/api/wgtcptunnel/enable/{configuration}")
}

pub fn tcp_tunnel_disable(configuration: &str) -> String {
    format!("/api/wgtcptunnel/disable/{configuration}")
}

pub fn cloudflare_enable(configuration: &str) -> String {
    format!("/api/cloudflare/tunnel/enable/{configuration}")
}

pub fn cloudflare_disable(configuration: &str) -> String {
    format!("/api/cloudflare/tunnel/disable/{configuration}")
}

pub fn data(value: &Value) -> Option<&Value> {
    value.get("data")
}

pub fn arr(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .cloned()
        .or_else(|| value.get("data").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

pub fn string_at<'a>(value: &'a Value, path: &[&str]) -> String {
    let mut cursor = value;
    for key in path {
        cursor = match cursor.get(*key) {
            Some(next) => next,
            None => return String::new(),
        };
    }
    match cursor {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

pub fn bool_at(value: &Value, path: &[&str]) -> bool {
    let mut cursor = value;
    for key in path {
        cursor = match cursor.get(*key) {
            Some(next) => next,
            None => return false,
        };
    }
    cursor
        .as_bool()
        .or_else(|| cursor.as_i64().map(|number| number != 0))
        .unwrap_or_else(|| {
            cursor
                .as_str()
                .map(|text| text.eq_ignore_ascii_case("true"))
                .unwrap_or(false)
        })
}

pub fn f64_at(value: &Value, path: &[&str]) -> f64 {
    let mut cursor = value;
    for key in path {
        cursor = match cursor.get(*key) {
            Some(next) => next,
            None => return 0.0,
        };
    }
    cursor
        .as_f64()
        .or_else(|| cursor.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0.0)
}
