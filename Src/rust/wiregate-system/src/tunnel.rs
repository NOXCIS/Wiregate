// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Supervised helper processes: `wg-tcp-tunnel`, `cloudflared`, and Tor.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tracing::{info, warn};

use crate::error::{Result, SystemError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelConfig {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub log_path: PathBuf,
}

impl TunnelConfig {
    pub fn new(name: impl Into<String>, program: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            program: program.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            log_path: PathBuf::from("/tmp/wiregate-tunnel.log"),
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    pub fn log_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.log_path = path.into();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub name: String,
    pub binary: String,
    pub log_path: String,
    pub uptime_seconds: Option<u64>,
    pub last_log: Vec<String>,
}

#[derive(Debug)]
pub struct TunnelSupervisor {
    config: TunnelConfig,
    child: Option<Child>,
    started: Option<Instant>,
}

impl TunnelSupervisor {
    pub fn new(config: TunnelConfig) -> Self {
        Self {
            config,
            child: None,
            started: None,
        }
    }

    pub fn config(&self) -> &TunnelConfig {
        &self.config
    }

    pub fn pid(&mut self) -> Option<u32> {
        self.child.as_ref()?;
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    self.started = None;
                    None
                }
                Ok(None) => child.id(),
                Err(_) => None,
            }
        } else {
            None
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.pid().is_some()
    }

    pub async fn start(&mut self) -> Result<u32> {
        if self.is_running() {
            return Err(SystemError::Process(format!(
                "{} is already running",
                self.config.name
            )));
        }
        if !self.config.program.exists() && path_search(&self.config.program).is_none() {
            return Err(SystemError::Process(format!(
                "{} binary not found: {}",
                self.config.name,
                self.config.program.display()
            )));
        }
        if let Some(parent) = self.config.log_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        rotate_large_log(&self.config.log_path, 5 * 1024 * 1024).await;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.config.log_path)?;
        let log_err = log.try_clone()?;

        let mut command = Command::new(&self.config.program);
        command
            .args(&self.config.args)
            .envs(&self.config.env)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err))
            .kill_on_drop(false);
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        let child = command.spawn().map_err(|err| {
            SystemError::Process(format!("failed to start {}: {err}", self.config.name))
        })?;
        let pid = child.id();
        self.child = Some(child);
        self.started = Some(Instant::now());
        info!(
            target: "wiregate_audit",
            name = %self.config.name,
            pid = ?pid,
            "supervised process started"
        );
        pid.ok_or_else(|| SystemError::Process("process exited before reporting a pid".to_string()))
    }

    pub async fn stop(&mut self) -> Result<Option<u32>> {
        let Some(mut child) = self.child.take() else {
            self.started = None;
            return Ok(None);
        };
        let pid = child.id();
        #[cfg(unix)]
        if let Some(pid) = pid {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid as i32),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
        #[cfg(not(unix))]
        {
            let _ = child.start_kill();
        }
        match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            Ok(Ok(_)) => {}
            _ => {
                warn!(
                    target: "wiregate_audit",
                    name = %self.config.name,
                    ?pid,
                    "process did not stop gracefully; killing"
                );
                child.kill().await.ok();
                child.wait().await.ok();
            }
        }
        self.started = None;
        info!(
            target: "wiregate_audit",
            name = %self.config.name,
            ?pid,
            "supervised process stopped"
        );
        Ok(pid)
    }

    pub async fn restart(&mut self) -> Result<u32> {
        self.stop().await.ok();
        self.start().await
    }

    pub async fn status(&mut self) -> TunnelStatus {
        let running = self.is_running();
        let pid = if running { self.pid() } else { None };
        let uptime_seconds = if running {
            self.started.map(|started| started.elapsed().as_secs())
        } else {
            None
        };
        let last_log = if running {
            last_log_lines(&self.config.log_path, 25).await
        } else {
            Vec::new()
        };
        TunnelStatus {
            running,
            pid,
            name: self.config.name.clone(),
            binary: self.config.program.to_string_lossy().into_owned(),
            log_path: self.config.log_path.to_string_lossy().into_owned(),
            uptime_seconds,
            last_log,
        }
    }
}

fn path_search(program: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return program.exists().then(|| program.to_path_buf());
    }
    let name = program.to_string_lossy();
    for directory in std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
    {
        let candidate = Path::new(directory).join(name.as_ref());
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

async fn rotate_large_log(path: &Path, cap: u64) {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return;
    };
    if metadata.len() > cap {
        let rotated = path.with_extension(format!(
            "{}.1",
            path.extension()
                .and_then(|value| value.to_str())
                .unwrap_or("log")
        ));
        tokio::fs::rename(path, rotated).await.ok();
    }
}

async fn last_log_lines(path: &Path, count: usize) -> Vec<String> {
    let Ok(content) = tokio::fs::read_to_string(path).await else {
        return Vec::new();
    };
    let lines: Vec<&str> = content.lines().collect();
    lines[lines.len().saturating_sub(count)..]
        .iter()
        .map(|line| redact_secrets(line))
        .collect()
}

static JWT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b")
        .expect("valid regex")
});
static HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(authorization|cf-access-token|proxy-authorization)\s*[:=][^\r\n]*")
        .expect("valid regex")
});
static BEARER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(bearer|token|secret)\s+[A-Za-z0-9_\-\.]{12,}").expect("valid regex")
});

pub fn redact_secrets(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let text = JWT_RE.replace_all(text, "eyJ***REDACTED***");
    let text = HEADER_RE.replace_all(&text, "$1: ***REDACTED***");
    BEARER_RE
        .replace_all(&text, "$1 ***REDACTED***")
        .into_owned()
}

/// Build the exact argv used by the Python `wg-tcp-tunnel` supervisor.
#[allow(clippy::too_many_arguments)]
pub fn wg_tcp_tunnel_config(
    name: &str,
    binary: impl Into<PathBuf>,
    bind_address: &str,
    tcp_port: u16,
    udp_ports: &[u16],
    websocket: bool,
    tls: Option<(&str, &str, Option<&str>)>,
    log_path: impl Into<PathBuf>,
    max_connections: usize,
    max_queue_size: usize,
    threads: Option<usize>,
    cpu_affinity: Option<&str>,
) -> TunnelConfig {
    let mut config = TunnelConfig::new(name, binary)
        .arg("-T")
        .arg(format!("{bind_address}:{tcp_port}"))
        .log_path(log_path)
        .env("MAX_CONNECTIONS", max_connections.to_string())
        .env("MAX_QUEUE_SIZE", max_queue_size.to_string());
    for port in udp_ports {
        config = config.arg("-u").arg(format!("127.0.0.1:{port}"));
    }
    if websocket {
        config = config.arg("--web-socket");
    }
    if let Some((cert, key, ca)) = tls {
        config = config
            .arg("--tls")
            .arg("--tls-cert")
            .arg(cert)
            .arg("--tls-key")
            .arg(key);
        if let Some(ca) = ca {
            config = config.arg("--tls-ca").arg(ca);
        }
    }
    if let Some(threads) = threads {
        config = config.env("WG_TCP_TUNNEL_THREADS", threads.to_string());
    }
    if let Some(affinity) = cpu_affinity {
        config = config.env("WG_TCP_TUNNEL_CPU_AFFINITY", affinity);
    }
    config
}

pub fn cloudflared_config(
    binary: impl Into<PathBuf>,
    token: &str,
    log_path: impl Into<PathBuf>,
) -> TunnelConfig {
    TunnelConfig::new("cloudflared", binary)
        .arg("--no-autoupdate")
        .arg("tunnel")
        .arg("run")
        .env("TUNNEL_TOKEN", token)
        .log_path(log_path)
}

pub fn find_binary(candidates: &[&str]) -> PathBuf {
    for candidate in candidates {
        let path = Path::new(candidate);
        if path.is_file() {
            return path.to_path_buf();
        }
    }
    PathBuf::from(candidates.last().copied().unwrap_or("true"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_headers() {
        let text = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz\nBearer zzzzzzzzzzzzzzz";
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("abcdefghijklmnopqrstuvwxyz"));
        assert!(redacted.contains("REDACTED"));
    }

    #[test]
    fn builds_wg_tcp_argv() {
        let config = wg_tcp_tunnel_config(
            "wg0",
            "/WireGate/wg-tcp-tunnel",
            "0.0.0.0",
            443,
            &[51820, 51821],
            true,
            None,
            "/tmp/wg0.log",
            1024,
            2048,
            Some(4),
            None,
        );
        assert_eq!(
            config.args,
            vec![
                "-T",
                "0.0.0.0:443",
                "-u",
                "127.0.0.1:51820",
                "-u",
                "127.0.0.1:51821",
                "--web-socket"
            ]
        );
        assert_eq!(config.env["MAX_CONNECTIONS"], "1024");
    }

    #[tokio::test]
    async fn supervises_a_short_lived_process() {
        let config = TunnelConfig::new("test", "/bin/sh")
            .arg("-c")
            .arg("sleep 0.2")
            .log_path(std::env::temp_dir().join("wiregate-supervisor-test.log"));
        let mut supervisor = TunnelSupervisor::new(config);
        let pid = supervisor.start().await.unwrap();
        assert!(pid > 0);
        assert!(supervisor.status().await.running);
        supervisor.stop().await.unwrap();
        assert!(!supervisor.status().await.running);
    }
}
