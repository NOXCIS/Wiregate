// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! WireGuard and AmneziaWG lifecycle operations.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::command::{CommandError, CommandOutput, CommandRequest, CommandRunner};
use crate::error::{Result, SystemError};
use crate::stats::{parse_show_dump, DumpPeer, InterfaceDump};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WgVariant {
    Wg,
    Awg,
}

impl WgVariant {
    pub fn as_str(self) -> &'static str {
        match self {
            WgVariant::Wg => "wg",
            WgVariant::Awg => "awg",
        }
    }

    pub fn binary(self) -> &'static str {
        self.as_str()
    }

    pub fn quick(self) -> &'static str {
        match self {
            WgVariant::Wg => "wg-quick",
            WgVariant::Awg => "awg-quick",
        }
    }

    pub fn conf_root(self) -> &'static str {
        match self {
            WgVariant::Wg => "/etc/wireguard",
            WgVariant::Awg => "/etc/amnezia/amneziawg",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PeerSetOptions {
    pub allowed_ips: Option<String>,
    pub preshared_key: Option<String>,
    pub endpoint: Option<String>,
    pub persistent_keepalive: Option<u32>,
    pub remove: bool,
}

/// Arguments for syncing one existing peer's mutable settings.
#[derive(Debug, Clone, Copy)]
pub struct PeerSyncRequest<'a> {
    pub name: &'a str,
    pub variant: WgVariant,
    pub public_key: &'a str,
    pub allowed_ips: &'a [String],
    pub preshared_key: Option<&'a str>,
    pub endpoint: Option<&'a str>,
    pub keepalive: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct WgBackend {
    pub runner: CommandRunner,
    pub conf_path: PathBuf,
    pub awg_conf_path: PathBuf,
}

impl Default for WgBackend {
    fn default() -> Self {
        Self {
            runner: CommandRunner::new(),
            conf_path: PathBuf::from("/etc/wireguard"),
            awg_conf_path: PathBuf::from("/etc/amnezia/amneziawg"),
        }
    }
}

impl WgBackend {
    pub fn new(runner: CommandRunner, conf_path: impl Into<PathBuf>) -> Self {
        Self {
            runner,
            conf_path: conf_path.into(),
            awg_conf_path: PathBuf::from("/etc/amnezia/amneziawg"),
        }
    }

    pub fn with_awg_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.awg_conf_path = path.into();
        self
    }

    pub fn conf_dir(&self, variant: WgVariant) -> &Path {
        match variant {
            WgVariant::Wg => &self.conf_path,
            WgVariant::Awg => &self.awg_conf_path,
        }
    }

    pub fn config_file(&self, variant: WgVariant, name: &str) -> PathBuf {
        self.conf_dir(variant).join(format!("{name}.conf"))
    }

    fn check_name(name: &str) -> Result<()> {
        wiregate_domain::validate::validate_interface_name(name)
            .map_err(|err| SystemError::Validation(err.to_string()))?;
        Ok(())
    }

    async fn binary(&self, variant: WgVariant, args: &[String]) -> Result<CommandOutput> {
        let program = variant.binary();
        let request = args.iter().fold(
            CommandRequest::new(program).timeout(Duration::from_secs(30)),
            |request, arg| request.arg(arg.clone()),
        );
        self.runner
            .run_checked(request)
            .await
            .map_err(SystemError::from)
    }

    pub async fn generate_private_key(&self, variant: WgVariant) -> Result<String> {
        let output = self.binary(variant, &["genkey".to_string()]).await?;
        let key = output.stdout_trimmed().to_string();
        if key.is_empty() {
            return Err(SystemError::Command(crate::command::CommandError::Failed(
                "wg genkey returned an empty key".to_string(),
            )));
        }
        Ok(key)
    }

    pub async fn generate_preshared_key(&self, variant: WgVariant) -> Result<String> {
        let output = self.binary(variant, &["genpsk".to_string()]).await?;
        let key = output.stdout_trimmed().to_string();
        if key.is_empty() {
            return Err(SystemError::Command(crate::command::CommandError::Failed(
                "wg genpsk returned an empty key".to_string(),
            )));
        }
        Ok(key)
    }

    pub async fn derive_public_key(&self, variant: WgVariant, private_key: &str) -> Result<String> {
        let request = CommandRequest::new(variant.binary())
            .arg("pubkey")
            .stdin(format!("{private_key}\n"));
        let output = self
            .runner
            .run_checked(request)
            .await
            .map_err(SystemError::from)?;
        let key = output.stdout_trimmed().to_string();
        if key.is_empty() {
            return Err(SystemError::Command(CommandError::Failed(
                "wg pubkey returned an empty key".to_string(),
            )));
        }
        Ok(key)
    }

    pub async fn show_dump(&self, name: &str, variant: WgVariant) -> Result<InterfaceDump> {
        Self::check_name(name)?;
        let output = self
            .binary(
                variant,
                &["show".to_string(), name.to_string(), "dump".to_string()],
            )
            .await?;
        Ok(parse_show_dump(&output.stdout, false))
    }

    pub async fn show_peers(&self, name: &str, variant: WgVariant) -> Result<Vec<DumpPeer>> {
        Ok(self.show_dump(name, variant).await?.peers)
    }

    pub async fn show_transfer(
        &self,
        name: &str,
        variant: WgVariant,
    ) -> Result<Vec<(String, u64, u64)>> {
        Self::check_name(name)?;
        let output = self
            .binary(
                variant,
                &["show".to_string(), name.to_string(), "transfer".to_string()],
            )
            .await?;
        let mut rows = Vec::new();
        for line in output.stdout.lines() {
            let mut fields = line.split('\t');
            let Some(key) = fields.next() else { continue };
            if key.trim().is_empty() {
                continue;
            }
            let rx = fields
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let tx = fields
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            rows.push((key.to_string(), rx, tx));
        }
        Ok(rows)
    }

    pub async fn add_peer(
        &self,
        name: &str,
        variant: WgVariant,
        public_key: &str,
        options: &PeerSetOptions,
    ) -> Result<CommandOutput> {
        let mut args = vec![
            "set".to_string(),
            name.to_string(),
            "peer".to_string(),
            public_key.to_string(),
        ];
        let mut temp: Option<NamedTempFile> = None;
        if let Some(preshared) = options
            .preshared_key
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            let mut file = NamedTempFile::new()
                .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
            file.write_all(preshared.as_bytes())
                .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
            file.flush()
                .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
            args.push("preshared-key".to_string());
            args.push(file.path().to_string_lossy().into_owned());
            temp = Some(file);
        }
        if let Some(allowed_ips) = &options.allowed_ips {
            args.push("allowed-ips".to_string());
            args.push(allowed_ips.clone());
        }
        if let Some(endpoint) = &options.endpoint {
            if !endpoint.is_empty() {
                args.push("endpoint".to_string());
                args.push(endpoint.clone());
            }
        }
        if let Some(keepalive) = options.persistent_keepalive {
            args.push("persistent-keepalive".to_string());
            args.push(keepalive.to_string());
        }
        if options.remove {
            args.push("remove".to_string());
        }
        let result = self.binary(variant, &args).await;
        drop(temp);
        result
    }

    pub async fn remove_peer(
        &self,
        name: &str,
        variant: WgVariant,
        public_key: &str,
    ) -> Result<CommandOutput> {
        let args = vec![
            "set".to_string(),
            name.to_string(),
            "peer".to_string(),
            public_key.to_string(),
            "remove".to_string(),
        ];
        self.binary(variant, &args).await
    }

    pub async fn set_private_key(
        &self,
        name: &str,
        variant: WgVariant,
        private_key: &str,
    ) -> Result<CommandOutput> {
        let mut file = NamedTempFile::new()
            .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
        file.write_all(private_key.as_bytes())
            .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
        file.flush()
            .map_err(|err| SystemError::Command(CommandError::Failed(err.to_string())))?;
        let args = vec![
            "set".to_string(),
            name.to_string(),
            "private-key".to_string(),
            file.path().to_string_lossy().into_owned(),
        ];
        let result = self.binary(variant, &args).await;
        drop(file);
        result
    }

    async fn helper(&self, script: &str, args: &[&str]) -> Result<CommandOutput> {
        self.runner
            .run_checked(
                CommandRequest::new(&self.runner.sbin_script(script)).args(args.iter().copied()),
            )
            .await
            .map_err(SystemError::from)
    }

    pub async fn up(&self, name: &str, variant: WgVariant) -> Result<CommandOutput> {
        Self::check_name(name)?;
        self.helper("wg-quick-up.sh", &[variant.as_str(), name])
            .await
    }

    pub async fn down(&self, name: &str, variant: WgVariant) -> Result<CommandOutput> {
        Self::check_name(name)?;
        self.helper("wg-quick-down.sh", &[variant.as_str(), name])
            .await
    }

    pub async fn save(&self, name: &str, variant: WgVariant) -> Result<CommandOutput> {
        Self::check_name(name)?;
        self.runner
            .run_checked(CommandRequest::new(variant.quick()).arg("save").arg(name))
            .await
            .map_err(SystemError::from)
    }

    pub async fn strip(&self, name: &str, variant: WgVariant) -> Result<String> {
        Self::check_name(name)?;
        let output = self
            .runner
            .run_checked(CommandRequest::new(variant.quick()).arg("strip").arg(name))
            .await
            .map_err(SystemError::from)?;
        Ok(output.stdout)
    }

    pub async fn interface_up(&self, name: &str) -> bool {
        let sysfs = Path::new("/sys/class/net").join(name);
        if sysfs.exists() {
            return true;
        }
        // Non-Linux development hosts, and containers without sysfs mounted.
        self.helper("ip-netlink.sh", &["addr-show", name])
            .await
            .is_ok()
    }

    pub async fn list_interfaces(&self, variant: WgVariant) -> Result<Vec<String>> {
        let output = self
            .binary(variant, &["show".to_string(), "interfaces".to_string()])
            .await;
        match output {
            Ok(output) => Ok(output
                .stdout
                .split_whitespace()
                .map(ToString::to_string)
                .collect()),
            // `wg show interfaces` is rejected by the allow-list because
            // "interfaces" is not a documented WG action; fall back to an
            // empty list rather than failing status collection.
            Err(SystemError::Command(CommandError::InvalidArguments(_))) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    pub async fn sync_peer(&self, request: PeerSyncRequest<'_>) -> Result<CommandOutput> {
        let options = PeerSetOptions {
            allowed_ips: Some(request.allowed_ips.join(",")),
            preshared_key: request.preshared_key.map(ToString::to_string),
            endpoint: request.endpoint.map(ToString::to_string),
            persistent_keepalive: request.keepalive,
            remove: false,
        };
        self.add_peer(request.name, request.variant, request.public_key, &options)
            .await
    }

    pub async fn fix_permissions(&self) -> Result<CommandOutput> {
        self.helper("fix-permissions.sh", &[]).await
    }

    pub async fn fix_config_permissions(&self, name: &str) -> Result<CommandOutput> {
        Self::check_name(name)?;
        let file = format!("{name}.conf");
        self.helper("fix-config-perms.sh", &[file.as_str()]).await
    }

    pub async fn flush_ipv6(&self, name: &str) -> Result<CommandOutput> {
        Self::check_name(name)?;
        self.helper("ip-netlink.sh", &["addr-flush", name]).await
    }

    pub async fn add_address(&self, name: &str, address: &str) -> Result<CommandOutput> {
        Self::check_name(name)?;
        self.helper("ip-netlink.sh", &["addr-add", name, address])
            .await
    }

    /// Extract the IPv6 address from a WireGuard config's Address line.
    pub fn ipv6_address(conf: &str) -> Option<String> {
        for line in conf.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("Address") {
                continue;
            }
            let Some((_, value)) = trimmed.split_once('=') else {
                continue;
            };
            for part in value.split(',') {
                let part = part.trim();
                if part.contains(':') {
                    return Some(part.to_string());
                }
            }
        }
        None
    }

    /// Read the config file, tolerating transient permission errors caused by
    /// `wg-quick save` having rewritten it as root.
    pub async fn read_config(&self, variant: WgVariant, name: &str) -> Result<String> {
        Self::check_name(name)?;
        let path = self.config_file(variant, name);
        match tokio::fs::read_to_string(&path).await {
            Ok(content) => Ok(content),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                self.fix_config_permissions(name).await.ok();
                tokio::fs::read_to_string(&path)
                    .await
                    .map_err(SystemError::Io)
            }
            Err(err) => Err(SystemError::Io(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_ipv6_address() {
        let conf = "[Interface]\nAddress = 10.0.0.1/24, fd00::1/64\n";
        assert_eq!(WgBackend::ipv6_address(conf).as_deref(), Some("fd00::1/64"));
        assert_eq!(
            WgBackend::ipv6_address("[Interface]\nAddress = 10.0.0.1/24"),
            None
        );
    }

    #[test]
    fn rejects_bad_interface_names() {
        assert!(WgBackend::check_name("bad;name").is_err());
        assert!(WgBackend::check_name("wg0").is_ok());
    }
}
