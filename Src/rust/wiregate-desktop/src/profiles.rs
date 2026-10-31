// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Desktop connection profiles.
//!
//! Profiles never contain credentials. API keys live in the operating-system
//! keyring, and custom CA files are read at connect time so editing or rotating
//! the certificate is picked up without rebuilding a profile.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;
use wiregate_client::{ApiClient, ApiError, NativeTls};

const KEYRING_SERVICE: &str = "org.wiregate.desktop";
const PROFILE_FILE: &str = "profiles.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub insecure: bool,
    pub ca_cert_path: Option<String>,
    pub pinned_sha256: Option<String>,
    pub api_key_saved: bool,
    pub username: String,
    pub last_connected: Option<String>,
}

impl Profile {
    pub fn new() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            base_url: "https://127.0.0.1:6060".into(),
            ..Self::default()
        }
    }

    pub fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            self.base_url.trim()
        } else {
            trimmed
        }
    }

    pub fn host(&self) -> String {
        Url::parse(&self.base_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| self.base_url.clone())
    }

    pub fn tls_label(&self) -> &'static str {
        if self.insecure {
            "Unverified TLS"
        } else if self.pinned_sha256.is_some() {
            "Pinned certificate"
        } else if self.ca_cert_path.is_some() {
            "Custom CA"
        } else {
            "System trust"
        }
    }

    pub fn normalized(&self) -> Result<Self, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give this profile a name".into());
        }
        let mut url = Url::parse(self.base_url.trim())
            .map_err(|_| "Server URL must be a complete http:// or https:// URL".to_string())?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("Server URL must start with http:// or https://".into());
        }
        if url.host_str().is_none() {
            return Err("Server URL is missing a host".into());
        }
        url.set_query(None);
        url.set_fragment(None);
        let mut normalized_url = url.to_string();
        while normalized_url.ends_with('/') {
            normalized_url.pop();
        }
        if self.insecure && url.scheme() == "http" {
            return Err("Unverified TLS only applies to https:// URLs".into());
        }
        let ca_cert_path = self
            .ca_cert_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_string);
        if let Some(path) = ca_cert_path.as_deref() {
            if !Path::new(path).is_file() {
                return Err(format!("CA certificate not found: {path}"));
            }
        }
        let pinned_sha256 = self
            .pinned_sha256
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if pinned_sha256.is_some() && ca_cert_path.is_some() {
            return Err("Use either a CA certificate or a pinned fingerprint, not both".into());
        }
        if let Some(fingerprint) = pinned_sha256.as_deref() {
            if !valid_fingerprint(fingerprint) {
                return Err("Pinned fingerprint must be a SHA-256 digest".into());
            }
        }
        Ok(Self {
            id: if self.id.is_empty() {
                new_id()
            } else {
                self.id.clone()
            },
            name: name.to_string(),
            base_url: normalized_url,
            insecure: self.insecure,
            ca_cert_path,
            pinned_sha256,
            api_key_saved: self.api_key_saved,
            username: self.username.trim().to_string(),
            last_connected: self.last_connected.clone(),
        })
    }

    pub fn ca_pem(&self) -> Result<Option<String>, String> {
        let Some(path) = self.ca_cert_path.as_deref() else {
            return Ok(None);
        };
        let pem = std::fs::read_to_string(path)
            .map_err(|error| format!("Unable to read CA certificate {path}: {error}"))?;
        if !pem.contains("BEGIN CERTIFICATE") {
            return Err(format!("{path} is not a PEM certificate"));
        }
        Ok(Some(pem))
    }

    pub fn api_key(&self) -> Option<String> {
        keyring_get(&self.id)
    }

    pub fn save_api_key(&mut self, key: Option<&str>) -> Result<(), String> {
        match key.map(str::trim).filter(|key| !key.is_empty()) {
            Some(key) => {
                keyring_set(&self.id, key)?;
                self.api_key_saved = true;
            }
            None => {
                let _ = keyring_delete(&self.id);
                self.api_key_saved = false;
            }
        }
        Ok(())
    }

    pub fn client(&self) -> Result<ApiClient, String> {
        let tls = NativeTls {
            insecure: self.insecure,
            ca_pem: self.ca_pem()?,
            pinned_sha256: self.pinned_sha256.clone(),
        };
        let client = ApiClient::native_with_tls(&self.base_url, tls)
            .map_err(|error: ApiError| error.message())?;
        if let Some(key) = self.api_key() {
            client.set_api_key(Some(key));
        }
        Ok(client)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProfileBook {
    pub profiles: Vec<Profile>,
    pub selected: Option<String>,
}

impl ProfileBook {
    pub fn load() -> Self {
        let Some(path) = store_path() else {
            return Self::default();
        };
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = store_path() else {
            return Err("Unable to locate the WireGate configuration directory".into());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Unable to create {}: {error}", parent.display()))?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Unable to encode profiles: {error}"))?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, bytes)
            .map_err(|error| format!("Unable to write {}: {error}", temporary.display()))?;
        restrict_permissions(&temporary);
        std::fs::rename(&temporary, &path)
            .map_err(|error| format!("Unable to save {}: {error}", path.display()))
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn upsert(&mut self, profile: Profile) {
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|existing| existing.id == profile.id)
        {
            *existing = profile.clone();
        } else {
            self.profiles.push(profile.clone());
        }
        self.selected = Some(profile.id);
    }

    pub fn remove(&mut self, id: &str) {
        self.profiles.retain(|profile| profile.id != id);
        let _ = keyring_delete(id);
        if self.selected.as_deref() == Some(id) {
            self.selected = self.profiles.first().map(|profile| profile.id.clone());
        }
    }

    pub fn touch(&mut self, id: &str, timestamp: String) {
        if let Some(profile) = self.profiles.iter_mut().find(|profile| profile.id == id) {
            profile.last_connected = Some(timestamp);
        }
        self.selected = Some(id.to_string());
    }
}

pub fn store_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "wiregate", "WireGate")
        .map(|dirs| dirs.config_dir().join(PROFILE_FILE))
}

fn new_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}")
}

fn valid_fingerprint(value: &str) -> bool {
    let compact = value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != ':')
        .collect::<String>();
    compact.len() == 64
        && compact
            .chars()
            .all(|character| character.is_ascii_hexdigit())
}

fn keyring_entry(profile_id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, profile_id)
        .map_err(|error| format!("Keyring is unavailable: {error}"))
}

fn keyring_set(profile_id: &str, key: &str) -> Result<(), String> {
    keyring_entry(profile_id)?
        .set_password(key)
        .map_err(|error| format!("Unable to store API key in the keyring: {error}"))
}

fn keyring_get(profile_id: &str) -> Option<String> {
    keyring_entry(profile_id)
        .ok()
        .and_then(|entry| entry.get_password().ok())
        .filter(|key| !key.is_empty())
}

fn keyring_delete(profile_id: &str) -> Result<(), String> {
    match keyring_entry(profile_id)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!("Unable to remove API key from keyring: {error}")),
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_trailing_slashes_and_names() {
        let profile = Profile {
            name: "  Lab  ".into(),
            base_url: "https://wiregate.example.com/".into(),
            ..Profile::new()
        };
        let normalized = profile.normalized().unwrap();
        assert_eq!(normalized.name, "Lab");
        assert_eq!(normalized.base_url, "https://wiregate.example.com");
        assert!(!normalized.id.is_empty());
    }

    #[test]
    fn rejects_bad_urls() {
        let profile = Profile {
            name: "Bad".into(),
            base_url: "wiregate.example.com".into(),
            ..Profile::new()
        };
        assert!(profile.normalized().is_err());
    }

    #[test]
    fn default_profile_is_loopback_https() {
        assert_eq!(Profile::new().base_url, "https://127.0.0.1:6060");
    }
}
