// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::collections::HashMap;

use indexmap::IndexMap;

use crate::error::{DomainError, Result};
use crate::model::Configuration;

/// In-memory index of loaded configurations. The database remains the source
/// of truth for peers; this registry mirrors the Python `Configurations` map.
#[derive(Debug, Default)]
pub struct ConfigRegistry {
    configs: IndexMap<String, Configuration>,
    by_port: HashMap<String, String>,
    by_address: HashMap<String, String>,
}

impl ConfigRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.configs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.configs.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Configuration> {
        self.configs.get(name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Configuration> {
        self.configs.get_mut(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.configs.contains_key(name)
    }

    pub fn list(&self) -> Vec<&Configuration> {
        self.configs.values().collect()
    }

    pub fn list_mut(&mut self) -> Vec<&mut Configuration> {
        self.configs.values_mut().collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.configs.keys().cloned().collect()
    }

    pub fn check_new(&self, config: &Configuration) -> Result<()> {
        if self.configs.contains_key(&config.name) {
            return Err(DomainError::Duplicate {
                field: "name".into(),
                value: config.name.clone(),
            });
        }
        if !config.listen_port.is_empty() {
            if let Some(existing) = self.by_port.get(&config.listen_port) {
                return Err(DomainError::Duplicate {
                    field: "listen port".into(),
                    value: format!("{} (used by {existing})", config.listen_port),
                });
            }
        }
        if !config.address.is_empty() {
            if let Some(existing) = self.by_address.get(&config.address) {
                return Err(DomainError::Duplicate {
                    field: "address".into(),
                    value: format!("{} (used by {existing})", config.address),
                });
            }
        }
        Ok(())
    }

    pub fn insert(&mut self, config: Configuration) -> Result<()> {
        self.check_new(&config)?;
        self.index_config(&config);
        self.configs.insert(config.name.clone(), config);
        Ok(())
    }

    /// Insert or replace without enforcing uniqueness against yourself.
    pub fn upsert(&mut self, config: Configuration) -> Result<()> {
        self.remove(&config.name);
        if self.configs.contains_key(&config.name) {
            return Err(DomainError::Duplicate {
                field: "name".into(),
                value: config.name.clone(),
            });
        }
        if !config.listen_port.is_empty() {
            if let Some(existing) = self.by_port.get(&config.listen_port) {
                return Err(DomainError::Duplicate {
                    field: "listen port".into(),
                    value: format!("{} (used by {existing})", config.listen_port),
                });
            }
        }
        self.index_config(&config);
        self.configs.insert(config.name.clone(), config);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Option<Configuration> {
        let removed = self.configs.shift_remove(name)?;
        self.by_port.retain(|_, value| value != name);
        self.by_address.retain(|_, value| value != name);
        Some(removed)
    }

    pub fn refresh_indexes(&mut self) {
        self.by_port.clear();
        self.by_address.clear();
        let indexes: Vec<(String, String, String)> = self
            .configs
            .values()
            .map(|config| {
                (
                    config.name.clone(),
                    config.listen_port.clone(),
                    config.address.clone(),
                )
            })
            .collect();
        for (name, port, address) in indexes {
            if !port.is_empty() {
                self.by_port.insert(port, name.clone());
            }
            if !address.is_empty() {
                self.by_address.insert(address, name);
            }
        }
    }

    fn index_config(&mut self, config: &Configuration) {
        if !config.listen_port.is_empty() {
            self.by_port
                .insert(config.listen_port.clone(), config.name.clone());
        }
        if !config.address.is_empty() {
            self.by_address
                .insert(config.address.clone(), config.name.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_file::ConfigFile;
    use crate::model::PeerDefaults;

    fn config(name: &str, port: &str, address: &str) -> Configuration {
        let mut raw = ConfigFile::parse(
            "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n",
        )
        .unwrap();
        raw.set_interface_value("ListenPort", port);
        raw.set_interface_value("Address", address);
        Configuration::from_config_file(
            name,
            format!("/tmp/{name}.conf"),
            raw,
            &PeerDefaults::default(),
        )
    }

    #[test]
    fn detects_duplicates() {
        let mut registry = ConfigRegistry::new();
        registry
            .insert(config("wg0", "51820", "10.0.0.1/24"))
            .unwrap();
        let err = registry
            .insert(config("wg1", "51820", "10.1.0.1/24"))
            .unwrap_err();
        assert!(err.to_string().contains("listen port"));
    }
}
