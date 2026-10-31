// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use chrono::Utc;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::db::Store;
use crate::error::Result;
use crate::records;
use wiregate_domain::model::Peer;

pub struct PeerRepository<'a> {
    store: &'a Store,
    config_name: String,
}

impl<'a> PeerRepository<'a> {
    pub fn new(store: &'a Store, config_name: impl Into<String>) -> Self {
        Self {
            store,
            config_name: config_name.into(),
        }
    }

    pub fn main_spec(&self) -> records::TableSpec {
        records::peer_table(&self.config_name)
    }

    pub fn restricted_spec(&self) -> records::TableSpec {
        records::restricted_table(&self.config_name)
    }

    pub fn deleted_spec(&self) -> records::TableSpec {
        records::deleted_table(&self.config_name)
    }

    pub fn transfer_spec(&self) -> records::TableSpec {
        records::transfer_table(&self.config_name)
    }

    pub async fn list(&self) -> Result<Vec<Peer>> {
        let records = self.store.list(&self.main_spec()).await?;
        Ok(records.iter().map(record_to_peer).collect())
    }

    pub async fn list_restricted(&self) -> Result<Vec<Peer>> {
        let records = self.store.list(&self.restricted_spec()).await?;
        Ok(records.iter().map(record_to_peer).collect())
    }

    pub async fn list_deleted(&self) -> Result<Vec<Peer>> {
        let records = self.store.list(&self.deleted_spec()).await?;
        Ok(records.iter().map(record_to_peer).collect())
    }

    pub async fn get(&self, peer_id: &str) -> Result<Option<Peer>> {
        Ok(self
            .store
            .get(&self.main_spec(), peer_id)
            .await?
            .as_ref()
            .map(record_to_peer))
    }

    pub async fn save(&self, peer: &Peer) -> Result<()> {
        self.store
            .upsert(&self.main_spec(), &peer_to_record(peer))
            .await
    }

    pub async fn save_restricted(&self, peer: &Peer) -> Result<()> {
        self.store
            .upsert(&self.restricted_spec(), &peer_to_record(peer))
            .await
    }

    pub async fn save_deleted(&self, peer: &Peer) -> Result<()> {
        self.store
            .upsert(&self.deleted_spec(), &peer_to_record(peer))
            .await
    }

    pub async fn update_fields(&self, peer_id: &str, fields: &Map<String, Value>) -> Result<bool> {
        self.store.update(&self.main_spec(), peer_id, fields).await
    }

    pub async fn delete(&self, peer_id: &str) -> Result<bool> {
        self.store.delete(&self.main_spec(), peer_id).await
    }

    pub async fn move_to_restricted(&self, peer_id: &str) -> Result<bool> {
        let Some(peer) = self.get(peer_id).await? else {
            return Ok(false);
        };
        self.save_restricted(&peer).await?;
        self.delete(peer_id).await?;
        Ok(true)
    }

    pub async fn move_from_restricted(&self, peer_id: &str) -> Result<bool> {
        let Some(record) = self.store.get(&self.restricted_spec(), peer_id).await? else {
            return Ok(false);
        };
        self.store.upsert(&self.main_spec(), &record).await?;
        self.store.delete(&self.restricted_spec(), peer_id).await?;
        Ok(true)
    }

    pub async fn move_to_deleted(&self, peer_id: &str) -> Result<bool> {
        let Some(peer) = self.get(peer_id).await? else {
            return Ok(false);
        };
        self.save_deleted(&peer).await?;
        self.delete(peer_id).await?;
        Ok(true)
    }

    pub async fn update_handshake(
        &self,
        peer_id: &str,
        handshake: &str,
        status: &str,
    ) -> Result<bool> {
        let mut fields = Map::new();
        fields.insert("latest_handshake".into(), json!(handshake));
        fields.insert("status".into(), json!(status));
        self.update_fields(peer_id, &fields).await
    }

    /// Persist cumulative transfer counters and append a transfer-history row.
    pub async fn update_transfer(
        &self,
        peer_id: &str,
        total_receive: f64,
        total_sent: f64,
        cumu_receive: f64,
        cumu_sent: f64,
    ) -> Result<()> {
        let total_data = total_receive + total_sent;
        let cumu_data = cumu_receive + cumu_sent;
        let mut fields = Map::new();
        fields.insert("total_receive".into(), json!(total_receive));
        fields.insert("total_sent".into(), json!(total_sent));
        fields.insert("total_data".into(), json!(total_data));
        fields.insert("cumu_receive".into(), json!(cumu_receive));
        fields.insert("cumu_sent".into(), json!(cumu_sent));
        fields.insert("cumu_data".into(), json!(cumu_data));
        self.update_fields(peer_id, &fields).await?;

        let history = json!({
            "id": Uuid::new_v4().to_string(),
            "total_receive": total_receive,
            "total_sent": total_sent,
            "total_data": total_data,
            "cumu_receive": cumu_receive,
            "cumu_sent": cumu_sent,
            "cumu_data": cumu_data,
            "time": Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        });
        self.store
            .insert(&self.transfer_spec(), history.as_object().unwrap())
            .await?;
        Ok(())
    }

    pub async fn transfer_history(&self) -> Result<Vec<Map<String, Value>>> {
        self.store.list(&self.transfer_spec()).await
    }
}

pub fn peer_to_record(peer: &Peer) -> Map<String, Value> {
    let mut record = Map::new();
    record.insert("id".into(), json!(peer.id));
    record.insert("private_key".into(), json!(peer.private_key));
    record.insert("DNS".into(), json!(peer.dns));
    record.insert(
        "endpoint_allowed_ip".into(),
        json!(peer.endpoint_allowed_ip),
    );
    record.insert("name".into(), json!(peer.name));
    record.insert("total_receive".into(), json!(peer.total_receive));
    record.insert("total_sent".into(), json!(peer.total_sent));
    record.insert("total_data".into(), json!(peer.total_data));
    record.insert("endpoint".into(), json!(peer.endpoint));
    record.insert("status".into(), json!(peer.status));
    record.insert("latest_handshake".into(), json!(peer.latest_handshake));
    record.insert("allowed_ip".into(), json!(peer.allowed_ip));
    record.insert("cumu_receive".into(), json!(peer.cumu_receive));
    record.insert("cumu_sent".into(), json!(peer.cumu_sent));
    record.insert("cumu_data".into(), json!(peer.cumu_data));
    record.insert(
        "traffic".into(),
        json!(serde_json::to_string(&peer.traffic).unwrap_or_else(|_| "[]".into())),
    );
    record.insert("mtu".into(), json!(peer.mtu));
    record.insert("keepalive".into(), json!(peer.keepalive));
    record.insert("remote_endpoint".into(), json!(peer.remote_endpoint));
    record.insert("preshared_key".into(), json!(peer.preshared_key));
    record.insert("address_v4".into(), json!(peer.address_v4));
    record.insert("address_v6".into(), json!(peer.address_v6));
    record.insert("upload_rate_limit".into(), json!(peer.upload_rate_limit));
    record.insert(
        "download_rate_limit".into(),
        json!(peer.download_rate_limit),
    );
    record.insert("scheduler_type".into(), json!(peer.scheduler_type));
    record.insert("I1".into(), json!(peer.i1));
    record.insert("I2".into(), json!(peer.i2));
    record.insert("I3".into(), json!(peer.i3));
    record.insert("I4".into(), json!(peer.i4));
    record.insert("I5".into(), json!(peer.i5));
    record.insert(
        "wgtcptunnel_enabled".into(),
        json!(peer.wgtcptunnel_enabled),
    );
    record
}

pub fn record_to_peer(record: &Map<String, Value>) -> Peer {
    Peer {
        id: get_string(record, "id"),
        private_key: get_string(record, "private_key"),
        preshared_key: get_string(record, "preshared_key"),
        name: get_string(record, "name"),
        allowed_ip: get_string(record, "allowed_ip"),
        endpoint_allowed_ip: get_string(record, "endpoint_allowed_ip"),
        dns: get_string(record, "DNS"),
        mtu: get_i64(record, "mtu").unwrap_or(1420) as i32,
        keepalive: get_i64(record, "keepalive").unwrap_or(0) as i32,
        remote_endpoint: get_string(record, "remote_endpoint"),
        i1: get_string(record, "I1"),
        i2: get_string(record, "I2"),
        i3: get_string(record, "I3"),
        i4: get_string(record, "I4"),
        i5: get_string(record, "I5"),
        wgtcptunnel_enabled: get_bool(record, "wgtcptunnel_enabled"),
        total_receive: get_f64(record, "total_receive"),
        total_sent: get_f64(record, "total_sent"),
        total_data: get_f64(record, "total_data"),
        cumu_receive: get_f64(record, "cumu_receive"),
        cumu_sent: get_f64(record, "cumu_sent"),
        cumu_data: get_f64(record, "cumu_data"),
        endpoint: get_string_or(record, "endpoint", "N/A"),
        latest_handshake: get_string_or(record, "latest_handshake", "N/A"),
        status: get_string_or(record, "status", "stopped"),
        upload_rate_limit: get_i64(record, "upload_rate_limit").unwrap_or(0),
        download_rate_limit: get_i64(record, "download_rate_limit").unwrap_or(0),
        scheduler_type: get_string_or(record, "scheduler_type", "htb"),
        traffic: parse_json_vec(record.get("traffic")),
        jobs: Vec::new(),
        share_link: Vec::new(),
        address_v4: optional_string(record, "address_v4"),
        address_v6: optional_string(record, "address_v6"),
    }
}

fn get_string(record: &Map<String, Value>, key: &str) -> String {
    record
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn get_string_or(record: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match record.get(key).and_then(Value::as_str) {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => fallback.to_string(),
    }
}

fn optional_string(record: &Map<String, Value>, key: &str) -> Option<String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn get_i64(record: &Map<String, Value>, key: &str) -> Option<i64> {
    record.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
    })
}

fn get_f64(record: &Map<String, Value>, key: &str) -> f64 {
    record
        .get(key)
        .and_then(|value| {
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
        })
        .unwrap_or(0.0)
}

fn get_bool(record: &Map<String, Value>, key: &str) -> bool {
    record
        .get(key)
        .map(|value| {
            value.as_bool().unwrap_or_else(|| {
                value
                    .as_i64()
                    .map(|value| value != 0)
                    .unwrap_or_else(|| matches!(value.as_str(), Some("1" | "true" | "yes")))
            })
        })
        .unwrap_or(false)
}

fn parse_json_vec(value: Option<&Value>) -> Vec<Value> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value {
        Value::String(raw) => serde_json::from_str(raw).unwrap_or_default(),
        Value::Array(values) => values.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Store;

    #[tokio::test]
    async fn peer_repository_moves_restricted() {
        let store = Store::connect_sqlite_memory().await.unwrap();
        store.ensure_config_schema("wg0").await.unwrap();
        let repo = PeerRepository::new(&store, "wg0");
        let peer = Peer {
            id: "peer1".into(),
            name: "laptop".into(),
            allowed_ip: "10.0.0.2/32".into(),
            status: "running".into(),
            ..Default::default()
        };
        repo.save(&peer).await.unwrap();
        assert_eq!(repo.list().await.unwrap().len(), 1);
        repo.move_to_restricted("peer1").await.unwrap();
        assert!(repo.list().await.unwrap().is_empty());
        assert_eq!(repo.list_restricted().await.unwrap().len(), 1);
        repo.move_from_restricted("peer1").await.unwrap();
        assert_eq!(repo.list().await.unwrap().len(), 1);
    }
}
