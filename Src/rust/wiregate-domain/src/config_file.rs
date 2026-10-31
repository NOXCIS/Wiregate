// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Lossless-ish WireGuard/AmneziaWG configuration file parsing.
//!
//! Parsing preserves the original file when no mutation happened. Once a
//! caller mutates a section, the file is rendered from the parsed sections in
//! their original key order. Unknown keys and peer comments survive.

use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::error::{DomainError, Result};

pub const INTERFACE_HEADER: &str = "[Interface]";
pub const PEER_HEADER: &str = "[Peer]";
pub const AWG_KEYS: &[&str] = &["Jc", "Jmin", "Jmax", "S1", "S2", "H1", "H2", "H3", "H4"];

#[derive(Debug, Clone, Default)]
pub struct Section {
    pub values: IndexMap<String, String>,
    order: Vec<String>,
}

impl Section {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut section = Self::new();
        for (key, value) in pairs {
            section.set(&key, value);
        }
        section
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn get_owned(&self, key: &str) -> String {
        self.get(key).unwrap_or_default().to_string()
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        if !self.values.contains_key(key) {
            self.order.push(key.to_string());
        }
        self.values.insert(key.to_string(), value);
    }

    pub fn remove(&mut self, key: &str) {
        self.values.shift_remove(key);
        self.order.retain(|existing| existing != key);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.order
            .iter()
            .filter_map(|key| self.values.get_key_value(key))
    }
}

#[derive(Debug, Clone, Default)]
pub struct PeerSection {
    pub values: Section,
    pub name: Option<String>,
    /// Comment lines seen before or inside this peer, preserved verbatim.
    pub comments: Vec<String>,
}

impl PeerSection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn public_key(&self) -> String {
        self.values.get_owned("PublicKey")
    }

    pub fn allowed_ips(&self) -> String {
        self.values.get_owned("AllowedIPs")
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.values.set(key, value);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ConfigFile {
    pub interface: Section,
    pub peers: Vec<PeerSection>,
    raw_lines: Vec<String>,
    dirty: bool,
}

impl ConfigFile {
    pub fn parse(content: &str) -> Result<Self> {
        let raw_lines: Vec<String> = content.lines().map(ToString::to_string).collect();
        let interface_start = raw_lines
            .iter()
            .position(|line| line.trim() == INTERFACE_HEADER)
            .ok_or_else(|| {
                DomainError::InvalidConfig("[Interface] section not found".to_string())
            })?;

        let mut interface = Section::new();
        let mut peers: Vec<PeerSection> = Vec::new();
        let mut current_peer: Option<PeerSection> = None;
        let mut in_interface = true;

        for line in raw_lines.iter().skip(interface_start + 1) {
            let trimmed = line.trim();
            if trimmed == PEER_HEADER {
                if let Some(peer) = current_peer.take() {
                    peers.push(peer);
                }
                current_peer = Some(PeerSection::new());
                in_interface = false;
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }

            if let Some(name) = trimmed.strip_prefix("#Name# =") {
                if let Some(peer) = current_peer.as_mut() {
                    peer.name = Some(name.trim().to_string());
                }
                continue;
            }
            if trimmed.starts_with('#') || trimmed.starts_with(';') {
                if let Some(peer) = current_peer.as_mut() {
                    peer.comments.push(line.clone());
                }
                continue;
            }

            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() {
                continue;
            }

            if in_interface {
                // Python's async parser concatenates duplicate interface keys.
                if let Some(existing) = interface.values.get(key).cloned() {
                    if !existing.is_empty() {
                        interface.set(key, format!("{existing}, {value}"));
                    } else {
                        interface.set(key, value);
                    }
                } else {
                    interface.set(key, value);
                }
            } else if let Some(peer) = current_peer.as_mut() {
                peer.set(key, value);
            }
        }
        if let Some(peer) = current_peer {
            peers.push(peer);
        }

        Ok(Self {
            interface,
            peers,
            raw_lines,
            dirty: false,
        })
    }

    pub fn parse_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Err(DomainError::ConfigNotFound(path.to_path_buf()));
        }
        let content = fs::read_to_string(path)?;
        Self::parse(&content)
    }

    pub fn new(interface: Section, peers: Vec<PeerSection>) -> Self {
        Self {
            interface,
            peers,
            raw_lines: Vec::new(),
            dirty: true,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Mark the parsed structure as modified so `render` rebuilds the file.
    pub fn touch(&mut self) {
        self.dirty = true;
    }

    pub fn interface_value(&self, key: &str) -> String {
        self.interface.get_owned(key)
    }

    pub fn set_interface_value(&mut self, key: &str, value: impl Into<String>) {
        self.interface.set(key, value);
        self.dirty = true;
    }

    pub fn protocol(&self) -> Protocol {
        if AWG_KEYS
            .iter()
            .any(|key| self.interface.values.contains_key(*key))
        {
            Protocol::AmneziaWg
        } else {
            Protocol::WireGuard
        }
    }

    pub fn add_peer(&mut self, peer: PeerSection) {
        self.peers.push(peer);
        self.dirty = true;
    }

    pub fn remove_peer(&mut self, public_key: &str) -> bool {
        let before = self.peers.len();
        self.peers
            .retain(|peer| peer.public_key() != public_key.trim());
        let removed = self.peers.len() != before;
        if removed {
            self.dirty = true;
        }
        removed
    }

    pub fn find_peer(&self, public_key: &str) -> Option<&PeerSection> {
        self.peers
            .iter()
            .find(|peer| peer.public_key() == public_key.trim())
    }

    pub fn find_peer_mut(&mut self, public_key: &str) -> Option<&mut PeerSection> {
        self.peers
            .iter_mut()
            .find(|peer| peer.public_key() == public_key.trim())
    }

    pub fn used_allowed_ips(&self, except_public_key: Option<&str>) -> Vec<String> {
        let mut used = Vec::new();
        for peer in &self.peers {
            if except_public_key
                .map(|key| peer.public_key() == key)
                .unwrap_or(false)
            {
                continue;
            }
            for ip in peer.allowed_ips().split(',') {
                let ip = ip.trim();
                if !ip.is_empty() {
                    used.push(ip.to_string());
                }
            }
        }
        used
    }

    pub fn render(&self) -> String {
        if !self.dirty {
            let mut out = self.raw_lines.join("\n");
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return out;
        }

        let mut out = String::new();
        out.push_str(INTERFACE_HEADER);
        out.push('\n');
        for (key, value) in self.interface.iter() {
            if !value.is_empty() {
                out.push_str(key);
                out.push_str(" = ");
                out.push_str(value);
                out.push('\n');
            }
        }
        for peer in &self.peers {
            out.push('\n');
            out.push_str(PEER_HEADER);
            out.push('\n');
            if let Some(name) = &peer.name {
                out.push_str("#Name# = ");
                out.push_str(name);
                out.push('\n');
            }
            for comment in &peer.comments {
                out.push_str(comment);
                out.push('\n');
            }
            for (key, value) in peer.values.iter() {
                if !value.is_empty() {
                    out.push_str(key);
                    out.push_str(" = ");
                    out.push_str(value);
                    out.push('\n');
                }
            }
        }
        out
    }

    pub fn write_atomic(&self, path: &Path) -> Result<()> {
        let content = self.render();
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp: PathBuf = path.with_extension("conf.tmp");
        fs::write(&tmp, content)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    WireGuard,
    AmneziaWg,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::WireGuard => "wireguard",
            Protocol::AmneziaWg => "amneziawg",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Protocol::WireGuard => "wg",
            Protocol::AmneziaWg => "awg",
        }
    }

    pub fn quick_command(self) -> &'static str {
        match self {
            Protocol::WireGuard => "wg-quick",
            Protocol::AmneziaWg => "awg-quick",
        }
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
#Name# = laptop
PublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=
AllowedIPs = 10.0.0.2/32
PersistentKeepalive = 25
"#;

    #[test]
    fn parses_interface_and_peer() {
        let config = ConfigFile::parse(SAMPLE).unwrap();
        assert_eq!(config.interface_value("ListenPort"), "51820");
        assert_eq!(config.peers.len(), 1);
        assert_eq!(config.peers[0].name.as_deref(), Some("laptop"));
        assert_eq!(config.peers[0].allowed_ips(), "10.0.0.2/32");
        assert_eq!(config.protocol(), Protocol::WireGuard);
    }

    #[test]
    fn untouched_round_trip_is_identical() {
        let config = ConfigFile::parse(SAMPLE).unwrap();
        assert_eq!(config.render(), SAMPLE);
    }

    #[test]
    fn detects_amnezia() {
        let config = ConfigFile::parse("[Interface]\nJc = 5\n").unwrap();
        assert_eq!(config.protocol(), Protocol::AmneziaWg);
    }

    #[test]
    fn mutation_renders_peer() {
        let mut config = ConfigFile::parse(SAMPLE).unwrap();
        let mut peer = PeerSection::new();
        peer.set("PublicKey", "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC=");
        peer.set("AllowedIPs", "10.0.0.3/32");
        config.add_peer(peer);
        let rendered = config.render();
        assert!(rendered.contains("[Peer]"));
        assert!(rendered.contains("10.0.0.3/32"));
    }
}
