// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Table specifications for the fixed and per-configuration schema.

use std::sync::LazyLock;

use regex::Regex;

pub static TABLE_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,62}$").expect("valid regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Text,
    Integer,
    Real,
    Bool,
    Timestamp,
}

#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub name: &'static str,
    pub kind: ColumnKind,
}

impl Column {
    pub const fn text(name: &'static str) -> Self {
        Self {
            name,
            kind: ColumnKind::Text,
        }
    }
    pub const fn integer(name: &'static str) -> Self {
        Self {
            name,
            kind: ColumnKind::Integer,
        }
    }
    pub const fn real(name: &'static str) -> Self {
        Self {
            name,
            kind: ColumnKind::Real,
        }
    }
    pub const fn boolean(name: &'static str) -> Self {
        Self {
            name,
            kind: ColumnKind::Bool,
        }
    }
    pub const fn timestamp(name: &'static str) -> Self {
        Self {
            name,
            kind: ColumnKind::Timestamp,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TableSpec {
    pub table: String,
    pub key: &'static str,
    pub columns: Vec<Column>,
    /// Python creates the API-key and share-link tables with unquoted SQL.
    /// On PostgreSQL that means lowercase physical identifiers.
    pub unquoted: bool,
}

impl TableSpec {
    fn new(table: impl Into<String>, key: &'static str, columns: &[Column]) -> Self {
        Self {
            table: table.into(),
            key,
            columns: columns.to_vec(),
            unquoted: false,
        }
    }

    fn new_unquoted(table: impl Into<String>, key: &'static str, columns: &[Column]) -> Self {
        Self {
            table: table.into(),
            key,
            columns: columns.to_vec(),
            unquoted: true,
        }
    }

    pub fn has_column(&self, name: &str) -> bool {
        self.columns.iter().any(|column| column.name == name)
    }
}

pub const PEER_COLUMNS: &[Column] = &[
    Column::text("id"),
    Column::text("private_key"),
    Column::text("DNS"),
    Column::text("endpoint_allowed_ip"),
    Column::text("name"),
    Column::real("total_receive"),
    Column::real("total_sent"),
    Column::real("total_data"),
    Column::text("endpoint"),
    Column::text("status"),
    Column::text("latest_handshake"),
    Column::text("allowed_ip"),
    Column::real("cumu_receive"),
    Column::real("cumu_sent"),
    Column::real("cumu_data"),
    Column::text("traffic"),
    Column::integer("mtu"),
    Column::integer("keepalive"),
    Column::text("remote_endpoint"),
    Column::text("preshared_key"),
    Column::text("address_v4"),
    Column::text("address_v6"),
    Column::integer("upload_rate_limit"),
    Column::integer("download_rate_limit"),
    Column::text("scheduler_type"),
    Column::text("I1"),
    Column::text("I2"),
    Column::text("I3"),
    Column::text("I4"),
    Column::text("I5"),
    Column::boolean("wgtcptunnel_enabled"),
];

pub const TRANSFER_COLUMNS: &[Column] = &[
    Column::text("id"),
    Column::real("total_receive"),
    Column::real("total_sent"),
    Column::real("total_data"),
    Column::real("cumu_receive"),
    Column::real("cumu_sent"),
    Column::real("cumu_data"),
    Column::timestamp("time"),
];

pub const CPS_METRICS_COLUMNS: &[Column] = &[
    Column::text("pattern_hash"),
    Column::text("i1"),
    Column::text("i2"),
    Column::text("i3"),
    Column::text("i4"),
    Column::text("i5"),
    Column::text("i1_library_id"),
    Column::text("i2_library_id"),
    Column::text("i3_library_id"),
    Column::text("i4_library_id"),
    Column::text("i5_library_id"),
    Column::integer("connection_attempts"),
    Column::integer("connection_successes"),
    Column::integer("connection_failures"),
    Column::real("avg_latency_ms"),
    Column::real("avg_throughput_mbps"),
    Column::timestamp("last_used"),
    Column::timestamp("last_updated"),
    Column::real("performance_score"),
];

pub const JOB_COLUMNS: &[Column] = &[
    Column::text("id"),
    Column::text("JobID"),
    Column::text("Configuration"),
    Column::text("Peer"),
    Column::text("Field"),
    Column::text("Operator"),
    Column::text("Value"),
    Column::timestamp("CreationDate"),
    Column::timestamp("ExpireDate"),
    Column::text("Action"),
    Column::timestamp("created_at"),
];

pub const JOB_LOG_COLUMNS: &[Column] = &[
    Column::text("id"),
    Column::text("LogID"),
    Column::text("JobID"),
    Column::timestamp("LogDate"),
    Column::boolean("Status"),
    Column::text("Message"),
    Column::timestamp("created_at"),
];

pub const BRUTE_FORCE_COLUMNS: &[Column] = &[
    Column::text("identifier"),
    Column::integer("attempts"),
    Column::timestamp("locked_until"),
    Column::timestamp("last_attempt"),
    Column::timestamp("updated_at"),
];

pub const TLSPIPE_COLUMNS: &[Column] = &[
    Column::text("config_name"),
    Column::text("password_encrypted"),
    Column::integer("wireguard_port"),
    Column::text("tls_server_name"),
    Column::boolean("enabled"),
    Column::timestamp("created_at"),
    Column::timestamp("updated_at"),
];

pub const WGTCPTUNNEL_COLUMNS: &[Column] = &[
    Column::text("config_name"),
    Column::integer("tcp_port"),
    Column::integer("wireguard_port"),
    Column::boolean("use_websocket"),
    Column::integer("max_connections"),
    Column::integer("max_queue_size"),
    Column::boolean("use_tls"),
    Column::text("tls_cert_path"),
    Column::text("tls_key_path"),
    Column::text("tls_ca_path"),
    Column::text("bind_address"),
    Column::boolean("enabled"),
    Column::timestamp("created_at"),
    Column::timestamp("updated_at"),
];

pub const CLOUDFLARE_COLUMNS: &[Column] = &[
    Column::text("config_name"),
    Column::text("tunnel_id"),
    Column::text("tunnel_name"),
    Column::text("zone"),
    Column::text("hostname"),
    Column::integer("service_port"),
    Column::text("token_enc"),
    Column::text("managed"),
    Column::text("service_token_id"),
    Column::text("status"),
    Column::boolean("enabled"),
    Column::timestamp("created_at"),
    Column::timestamp("updated_at"),
];

pub const API_KEY_COLUMNS: &[Column] = &[
    Column::text("KeyId"),
    Column::text("KeyHash"),
    Column::timestamp("CreatedAt"),
    Column::timestamp("ExpiredAt"),
];

pub const SHARE_COLUMNS: &[Column] = &[
    Column::text("ShareID"),
    Column::text("Configuration"),
    Column::text("Peer"),
    Column::timestamp("ExpireDate"),
    Column::timestamp("SharedDate"),
];

pub fn peer_table(name: &str) -> TableSpec {
    TableSpec::new(name, "id", PEER_COLUMNS)
}

pub fn restricted_table(name: &str) -> TableSpec {
    TableSpec::new(format!("{name}_restrict_access"), "id", PEER_COLUMNS)
}

pub fn deleted_table(name: &str) -> TableSpec {
    TableSpec::new(format!("{name}_deleted"), "id", PEER_COLUMNS)
}

pub fn transfer_table(name: &str) -> TableSpec {
    TableSpec::new(format!("{name}_transfer"), "id", TRANSFER_COLUMNS)
}

pub fn cps_metrics_table(name: &str) -> TableSpec {
    TableSpec::new(
        format!("{name}_cps_metrics"),
        "pattern_hash",
        CPS_METRICS_COLUMNS,
    )
}

pub fn jobs_table() -> TableSpec {
    TableSpec::new("PeerJobs", "JobID", JOB_COLUMNS)
}

pub fn job_logs_table() -> TableSpec {
    TableSpec::new("PeerJobLogs", "LogID", JOB_LOG_COLUMNS)
}

pub fn brute_force_table() -> TableSpec {
    TableSpec::new("brute_force_attempts", "identifier", BRUTE_FORCE_COLUMNS)
}

pub fn tlspipe_table() -> TableSpec {
    TableSpec::new("tlspipe_routes", "config_name", TLSPIPE_COLUMNS)
}

pub fn wgtcptunnel_table() -> TableSpec {
    TableSpec::new("wgtcptunnel_routes", "config_name", WGTCPTUNNEL_COLUMNS)
}

pub fn cloudflare_table() -> TableSpec {
    TableSpec::new("cloudflare_tunnels", "config_name", CLOUDFLARE_COLUMNS)
}

pub fn api_keys_table() -> TableSpec {
    TableSpec::new_unquoted("DashboardAPIKeys", "KeyId", API_KEY_COLUMNS)
}

pub fn share_links_table() -> TableSpec {
    TableSpec::new_unquoted("PeerShareLinks", "ShareID", SHARE_COLUMNS)
}

/// All fixed/global tables that must exist for a fresh deployment.
pub fn fixed_tables() -> Vec<TableSpec> {
    vec![
        jobs_table(),
        job_logs_table(),
        brute_force_table(),
        tlspipe_table(),
        wgtcptunnel_table(),
        cloudflare_table(),
        api_keys_table(),
        share_links_table(),
    ]
}

/// Per-configuration tables, including optional CPS metrics storage.
pub fn config_tables(name: &str) -> Vec<TableSpec> {
    vec![
        peer_table(name),
        restricted_table(name),
        deleted_table(name),
        transfer_table(name),
        cps_metrics_table(name),
    ]
}

pub fn validate_identifier(value: &str) -> crate::Result<()> {
    if TABLE_NAME_RE.is_match(value) {
        Ok(())
    } else {
        Err(crate::error::StoreError::InvalidIdentifier(
            value.to_string(),
        ))
    }
}

pub fn quote_ident(value: &str) -> crate::Result<String> {
    validate_identifier(value)?;
    Ok(format!("\"{}\"", value.replace('"', "\"\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dynamic_names() {
        assert!(validate_identifier("wg0").is_ok());
        assert!(validate_identifier("awg_home_1").is_ok());
        assert!(validate_identifier("bad name").is_err());
        assert!(quote_ident("wg0").unwrap() == "\"wg0\"");
    }
}
