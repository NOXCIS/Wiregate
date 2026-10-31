// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use wiregate_types::{ConfigurationDto, DataUsage, PeerDto};

use crate::config_file::{ConfigFile, PeerSection, Protocol};
use crate::error::{DomainError, Result};
use crate::keys;
use crate::validate::string_to_bool;

#[derive(Debug, Clone)]
pub struct PeerDefaults {
    pub dns: String,
    pub endpoint_allowed_ip: String,
    pub mtu: i32,
    pub keepalive: i32,
    pub remote_endpoint: String,
}

impl Default for PeerDefaults {
    fn default() -> Self {
        Self {
            dns: "1.1.1.1, 8.8.8.8".to_string(),
            endpoint_allowed_ip: "0.0.0.0/0, ::/0".to_string(),
            mtu: 1420,
            keepalive: 0,
            remote_endpoint: "".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Peer {
    pub id: String,
    pub private_key: String,
    pub preshared_key: String,
    pub name: String,
    pub allowed_ip: String,
    pub endpoint_allowed_ip: String,
    pub dns: String,
    pub mtu: i32,
    pub keepalive: i32,
    pub remote_endpoint: String,
    pub i1: String,
    pub i2: String,
    pub i3: String,
    pub i4: String,
    pub i5: String,
    pub wgtcptunnel_enabled: bool,
    pub total_receive: f64,
    pub total_sent: f64,
    pub total_data: f64,
    pub cumu_receive: f64,
    pub cumu_sent: f64,
    pub cumu_data: f64,
    pub endpoint: String,
    pub latest_handshake: String,
    pub status: String,
    pub upload_rate_limit: i64,
    pub download_rate_limit: i64,
    pub scheduler_type: String,
    pub traffic: Vec<Value>,
    pub jobs: Vec<Value>,
    pub share_link: Vec<Value>,
    pub address_v4: Option<String>,
    pub address_v6: Option<String>,
}

impl Peer {
    pub fn from_section(section: &PeerSection, defaults: &PeerDefaults) -> Self {
        let keepalive = section
            .values
            .get("PersistentKeepalive")
            .and_then(|value| value.trim().parse::<i32>().ok())
            .unwrap_or(defaults.keepalive);
        let allowed_ip = section.allowed_ips();
        let mut address_v4 = Vec::new();
        let mut address_v6 = Vec::new();
        for address in allowed_ip.split(',') {
            let address = address.trim();
            if address.is_empty() {
                continue;
            }
            if address.contains(':') {
                address_v6.push(address.to_string());
            } else {
                address_v4.push(address.to_string());
            }
        }

        Self {
            id: section.public_key(),
            private_key: String::new(),
            preshared_key: section.values.get_owned("PresharedKey"),
            name: section.name.clone().unwrap_or_default(),
            allowed_ip,
            endpoint_allowed_ip: defaults.endpoint_allowed_ip.clone(),
            dns: defaults.dns.clone(),
            mtu: defaults.mtu,
            keepalive,
            remote_endpoint: defaults.remote_endpoint.clone(),
            i1: section.values.get_owned("I1"),
            i2: section.values.get_owned("I2"),
            i3: section.values.get_owned("I3"),
            i4: section.values.get_owned("I4"),
            i5: section.values.get_owned("I5"),
            wgtcptunnel_enabled: false,
            total_receive: 0.0,
            total_sent: 0.0,
            total_data: 0.0,
            cumu_receive: 0.0,
            cumu_sent: 0.0,
            cumu_data: 0.0,
            endpoint: "N/A".to_string(),
            latest_handshake: "N/A".to_string(),
            status: "stopped".to_string(),
            upload_rate_limit: 0,
            download_rate_limit: 0,
            scheduler_type: "htb".to_string(),
            traffic: Vec::new(),
            jobs: Vec::new(),
            share_link: Vec::new(),
            address_v4: (!address_v4.is_empty()).then(|| address_v4.join(",")),
            address_v6: (!address_v6.is_empty()).then(|| address_v6.join(",")),
        }
    }

    pub fn to_dto(&self) -> PeerDto {
        PeerDto {
            id: self.id.clone(),
            private_key: self.private_key.clone(),
            preshared_key: self.preshared_key.clone(),
            name: self.name.clone(),
            allowed_ip: self.allowed_ip.clone(),
            endpoint_allowed_ip: self.endpoint_allowed_ip.clone(),
            dns: self.dns.clone(),
            mtu: self.mtu,
            keepalive: self.keepalive,
            remote_endpoint: self.remote_endpoint.clone(),
            i1: self.i1.clone(),
            i2: self.i2.clone(),
            i3: self.i3.clone(),
            i4: self.i4.clone(),
            i5: self.i5.clone(),
            wgtcptunnel_enabled: self.wgtcptunnel_enabled,
            total_receive: self.total_receive,
            total_sent: self.total_sent,
            total_data: self.total_data,
            cumu_receive: self.cumu_receive,
            cumu_sent: self.cumu_sent,
            cumu_data: self.cumu_data,
            endpoint: self.endpoint.clone(),
            latest_handshake: self.latest_handshake.clone(),
            status: self.status.clone(),
            upload_rate_limit: self.upload_rate_limit,
            download_rate_limit: self.download_rate_limit,
            scheduler_type: self.scheduler_type.clone(),
            traffic: self.traffic.clone(),
            jobs: self.jobs.clone(),
            share_link: self.share_link.clone(),
        }
    }

    pub fn to_section(&self) -> PeerSection {
        let mut section = PeerSection::new();
        section.set("PublicKey", self.id.clone());
        if !self.preshared_key.is_empty() {
            section.set("PresharedKey", self.preshared_key.clone());
        }
        section.set("AllowedIPs", self.allowed_ip.clone());
        if self.keepalive > 0 {
            section.set("PersistentKeepalive", self.keepalive.to_string());
        }
        for (key, value) in [
            ("I1", &self.i1),
            ("I2", &self.i2),
            ("I3", &self.i3),
            ("I4", &self.i4),
            ("I5", &self.i5),
        ] {
            if !value.is_empty() {
                section.set(key, value.clone());
            }
        }
        if !self.name.is_empty() {
            section.name = Some(self.name.clone());
        }
        section
    }

    pub fn total_bytes(&self) -> f64 {
        self.total_data + self.cumu_data
    }
}

#[derive(Debug, Clone)]
pub struct Configuration {
    pub name: String,
    pub private_key: String,
    pub public_key: String,
    pub address: String,
    pub listen_port: String,
    pub dns: String,
    pub table: String,
    pub mtu: i32,
    pub save_config: bool,
    pub pre_up: String,
    pub pre_down: String,
    pub post_up: String,
    pub post_down: String,
    pub jc: String,
    pub jmin: String,
    pub jmax: String,
    pub s1: String,
    pub s2: String,
    pub h1: String,
    pub h2: String,
    pub h3: String,
    pub h4: String,
    pub i1: String,
    pub i2: String,
    pub i3: String,
    pub i4: String,
    pub i5: String,
    pub peers: Vec<Peer>,
    pub restricted_peers: Vec<Peer>,
    pub config_path: PathBuf,
    pub status: bool,
    pub raw: ConfigFile,
}

impl Configuration {
    pub fn from_file(
        name: &str,
        path: impl Into<PathBuf>,
        defaults: &PeerDefaults,
    ) -> Result<Self> {
        let path = path.into();
        let raw = ConfigFile::parse_file(&path)?;
        let mut config = Self::from_config_file(name, path, raw, defaults);
        if !config.private_key.is_empty() {
            config.public_key = keys::public_key(&config.private_key).unwrap_or_default();
        }
        Ok(config)
    }

    pub fn from_config_file(
        name: &str,
        path: impl Into<PathBuf>,
        raw: ConfigFile,
        defaults: &PeerDefaults,
    ) -> Self {
        let peers = raw
            .peers
            .iter()
            .map(|section| Peer::from_section(section, defaults))
            .collect();
        Self {
            name: name.to_string(),
            private_key: raw.interface_value("PrivateKey"),
            public_key: String::new(),
            address: raw.interface_value("Address"),
            listen_port: raw.interface_value("ListenPort"),
            dns: raw.interface_value("DNS"),
            table: raw.interface_value("Table"),
            mtu: raw.interface_value("MTU").parse().unwrap_or(defaults.mtu),
            save_config: string_to_bool(&raw.interface_value("SaveConfig")),
            pre_up: raw.interface_value("PreUp"),
            pre_down: raw.interface_value("PreDown"),
            post_up: raw.interface_value("PostUp"),
            post_down: raw.interface_value("PostDown"),
            jc: raw.interface_value("Jc"),
            jmin: raw.interface_value("Jmin"),
            jmax: raw.interface_value("Jmax"),
            s1: raw.interface_value("S1"),
            s2: raw.interface_value("S2"),
            h1: raw.interface_value("H1"),
            h2: raw.interface_value("H2"),
            h3: raw.interface_value("H3"),
            h4: raw.interface_value("H4"),
            i1: raw.interface_value("I1"),
            i2: raw.interface_value("I2"),
            i3: raw.interface_value("I3"),
            i4: raw.interface_value("I4"),
            i5: raw.interface_value("I5"),
            peers,
            restricted_peers: Vec::new(),
            config_path: path.into(),
            status: false,
            raw,
        }
    }

    pub fn protocol(&self) -> Protocol {
        if !self.jc.is_empty()
            || !self.jmin.is_empty()
            || !self.jmax.is_empty()
            || !self.s1.is_empty()
            || !self.s2.is_empty()
        {
            Protocol::AmneziaWg
        } else {
            self.raw.protocol()
        }
    }

    pub fn refresh_public_key(&mut self) -> Result<()> {
        if self.private_key.is_empty() {
            self.public_key.clear();
            return Ok(());
        }
        self.public_key = keys::public_key(&self.private_key)?;
        Ok(())
    }

    pub fn total_data_usage(&self) -> DataUsage {
        let mut usage = DataUsage::default();
        for peer in &self.peers {
            usage.total += peer.cumu_data + peer.total_data;
            usage.sent += peer.cumu_sent + peer.total_sent;
            usage.receive += peer.cumu_receive + peer.total_receive;
        }
        usage
    }

    pub fn has_tor(&self) -> bool {
        let keywords = ["proxy", "tor", "transport", "dnsport", "9050", "9040"];
        [&self.pre_up, &self.post_up, &self.pre_down, &self.post_down]
            .iter()
            .any(|script| {
                let lower = script.to_lowercase();
                keywords.iter().any(|keyword| lower.contains(keyword))
            })
    }

    pub fn to_dto(&self) -> ConfigurationDto {
        ConfigurationDto {
            status: self.status,
            name: self.name.clone(),
            private_key: self.private_key.clone(),
            public_key: self.public_key.clone(),
            address: self.address.clone(),
            listen_port: self.listen_port.clone(),
            pre_up: self.pre_up.clone(),
            pre_down: self.pre_down.clone(),
            post_up: self.post_up.clone(),
            post_down: self.post_down.clone(),
            save_config: self.save_config,
            data_usage: self.total_data_usage(),
            connected_peers: self
                .peers
                .iter()
                .filter(|peer| peer.status == "running")
                .count(),
            total_peers: self.peers.len(),
            protocol: self.protocol().command().to_string(),
            has_tor: self.has_tor(),
            jc: Some(self.jc.clone()),
            jmin: Some(self.jmin.clone()),
            jmax: Some(self.jmax.clone()),
            s1: Some(self.s1.clone()),
            s2: Some(self.s2.clone()),
            h1: Some(self.h1.clone()),
            h2: Some(self.h2.clone()),
            h3: Some(self.h3.clone()),
            h4: Some(self.h4.clone()),
            i1: Some(self.i1.clone()),
            i2: Some(self.i2.clone()),
            i3: Some(self.i3.clone()),
            i4: Some(self.i4.clone()),
            i5: Some(self.i5.clone()),
            cps_adaptation: json!({}),
        }
    }

    pub fn find_peer(&self, id: &str) -> Option<&Peer> {
        self.peers.iter().find(|peer| peer.id == id)
    }

    pub fn find_peer_mut(&mut self, id: &str) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|peer| peer.id == id)
    }

    pub fn remove_peer(&mut self, id: &str) -> bool {
        let before = self.peers.len();
        self.peers.retain(|peer| peer.id != id);
        self.peers.len() != before
    }

    pub fn used_allowed_ips(&self, except: Option<&str>) -> Vec<String> {
        let mut used = Vec::new();
        for peer in &self.peers {
            if Some(peer.id.as_str()) == except {
                continue;
            }
            for ip in peer.allowed_ip.split(',') {
                let ip = ip.trim();
                if !ip.is_empty() {
                    used.push(ip.to_string());
                }
            }
        }
        used
    }

    /// Build a config file preserving unknown keys/comments from the last read.
    pub fn to_config_file(&self) -> ConfigFile {
        let mut raw = self.raw.clone();
        raw.set_interface_value("PrivateKey", self.private_key.clone());
        raw.set_interface_value("Address", self.address.clone());
        raw.set_interface_value("ListenPort", self.listen_port.clone());
        if self.dns.is_empty() {
            raw.interface.remove("DNS");
        } else {
            raw.set_interface_value("DNS", self.dns.clone());
        }
        if self.table.is_empty() {
            raw.interface.remove("Table");
        } else {
            raw.set_interface_value("Table", self.table.clone());
        }
        if self.mtu > 0 {
            raw.set_interface_value("MTU", self.mtu.to_string());
        }
        raw.set_interface_value(
            "SaveConfig",
            if self.save_config { "true" } else { "false" },
        );
        for (key, value) in [
            ("PreUp", &self.pre_up),
            ("PreDown", &self.pre_down),
            ("PostUp", &self.post_up),
            ("PostDown", &self.post_down),
            ("Jc", &self.jc),
            ("Jmin", &self.jmin),
            ("Jmax", &self.jmax),
            ("S1", &self.s1),
            ("S2", &self.s2),
            ("H1", &self.h1),
            ("H2", &self.h2),
            ("H3", &self.h3),
            ("H4", &self.h4),
            ("I1", &self.i1),
            ("I2", &self.i2),
            ("I3", &self.i3),
            ("I4", &self.i4),
            ("I5", &self.i5),
        ] {
            if value.is_empty() {
                raw.interface.remove(key);
            } else {
                raw.set_interface_value(key, value.clone());
            }
        }

        let mut desired = Vec::with_capacity(self.peers.len());
        for peer in &self.peers {
            desired.push(peer.id.clone());
            if let Some(section) = raw.find_peer_mut(&peer.id) {
                let updated = peer.to_section();
                section.values = updated.values;
                if updated.name.is_some() {
                    section.name = updated.name;
                }
            } else {
                raw.add_peer(peer.to_section());
            }
        }
        raw.peers
            .retain(|section| desired.contains(&section.public_key()));
        raw.touch();
        raw
    }

    pub fn write(&self) -> Result<()> {
        self.to_config_file().write_atomic(&self.config_path)
    }

    pub fn write_to(&self, path: &Path) -> Result<()> {
        self.to_config_file().write_atomic(path)
    }

    pub fn validate_basic(&self) -> Result<()> {
        crate::validate::validate_interface_name(&self.name)?;
        if self.private_key.is_empty() {
            return Err(DomainError::Validation(
                "Configuration has no private key".into(),
            ));
        }
        keys::decode_key(&self.private_key)?;
        crate::validate::validate_ip_networks(&self.address)?;
        if !self.listen_port.is_empty() {
            crate::validate::validate_port(&self.listen_port)?;
        }
        if !self.dns.is_empty() {
            crate::validate::validate_dns(&self.dns)?;
        }
        if self.mtu != 0 {
            crate::validate::validate_mtu(self.mtu)?;
        }
        for peer in &self.peers {
            keys::decode_key(&peer.id)?;
            crate::validate::validate_ip_networks(&peer.allowed_ip)?;
            if !peer.endpoint_allowed_ip.is_empty() {
                crate::validate::validate_ip_networks(&peer.endpoint_allowed_ip)?;
            }
            crate::validate::validate_dns(&peer.dns)?;
            crate::validate::validate_mtu(peer.mtu)?;
            crate::validate::validate_keepalive(peer.keepalive)?;
            if !peer.preshared_key.is_empty() {
                keys::decode_key(&peer.preshared_key)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[Interface]
PrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
Address = 10.0.0.1/24
ListenPort = 51820
SaveConfig = true

[Peer]
PublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=
AllowedIPs = 10.0.0.2/32
"#;

    #[test]
    fn builds_dto() {
        let raw = ConfigFile::parse(SAMPLE).unwrap();
        let config =
            Configuration::from_config_file("wg0", "/tmp/wg0.conf", raw, &PeerDefaults::default());
        let dto = config.to_dto();
        assert_eq!(dto.name, "wg0");
        assert_eq!(dto.total_peers, 1);
        assert_eq!(dto.protocol, "wg");
        assert_eq!(dto.address, "10.0.0.1/24");
    }

    #[test]
    fn dto_reports_awg_protocol() {
        let raw = ConfigFile::parse(SAMPLE).unwrap();
        let mut raw = raw;
        raw.set_interface_value("Jc", "5");
        let config = Configuration::from_config_file(
            "awg0",
            "/tmp/awg0.conf",
            raw,
            &PeerDefaults::default(),
        );
        assert_eq!(config.to_dto().protocol, "awg");
    }

    #[test]
    fn round_trip_includes_peers() {
        let raw = ConfigFile::parse(SAMPLE).unwrap();
        let config =
            Configuration::from_config_file("wg0", "/tmp/wg0.conf", raw, &PeerDefaults::default());
        let rendered = config.to_config_file().render();
        assert!(rendered.contains("PublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB="));
        assert!(rendered.contains("AllowedIPs = 10.0.0.2/32"));
    }
}
