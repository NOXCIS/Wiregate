// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! `traffic-weir` rate-limit application with per-interface serialization and
//! transient `tc` retry handling.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::command::{CommandOutput, CommandRequest, CommandRunner};

pub const SUCCESS_MSG: &str =
    "Successfully configured rate limiting for peer {peer} on interface {iface}";
pub const BATCH_SUCCESS_MSG: &str =
    "Batch mode successfully configured rate limiting for {count} peer(s) on interface {iface}";
pub const REMOVE_SUCCESS_MSG: &str =
    "Successfully removed rate limits for peer {peer} on interface {iface}";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeirEntry {
    pub peer: String,
    pub upload_rate: i64,
    pub download_rate: i64,
    pub allowed_ips: String,
    #[serde(default = "default_scheduler")]
    pub scheduler: String,
}

fn default_scheduler() -> String {
    "htb".to_string()
}

/// Arguments for applying a rate limit to one peer.
#[derive(Debug, Clone, Copy)]
pub struct PeerLimitRequest<'a> {
    pub interface: &'a str,
    pub protocol: &'a str,
    pub peer: &'a str,
    pub upload_rate: i64,
    pub download_rate: i64,
    pub allowed_ips: &'a str,
    pub scheduler: &'a str,
}

#[derive(Debug, Clone)]
pub struct WeirOutcome {
    pub success: bool,
    pub message: String,
    pub output: Option<CommandOutput>,
}

#[derive(Debug)]
pub struct TrafficWeirController {
    runner: CommandRunner,
    binary: PathBuf,
    retries: usize,
    retry_delay: Duration,
    single_timeout: Duration,
    batch_timeout_cap: Duration,
    locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl TrafficWeirController {
    pub fn new(runner: CommandRunner, binary: impl Into<PathBuf>) -> Self {
        let retries = std::env::var("WIREGATE_WEIR_RETRIES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3)
            .max(1);
        let retry_delay = std::env::var("WIREGATE_WEIR_RETRY_DELAY")
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .map(Duration::from_secs_f64)
            .unwrap_or(Duration::from_millis(250));
        let single_timeout = std::env::var("WIREGATE_WEIR_TIMEOUT")
            .ok()
            .and_then(|value| value.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(120));
        let batch_timeout_cap = std::env::var("WIREGATE_WEIR_BATCH_TIMEOUT")
            .ok()
            .and_then(|value| value.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(900));
        Self {
            runner,
            binary: binary.into(),
            retries,
            retry_delay,
            single_timeout,
            batch_timeout_cap,
            locks: StdMutex::new(HashMap::new()),
        }
    }

    pub fn default_binary(runner: CommandRunner) -> Self {
        Self::new(runner, "/WireGate/traffic-weir")
    }

    fn lock_for(&self, interface: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().expect("traffic-weir lock poisoned");
        locks
            .entry(interface.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn run_with_retry(
        &self,
        interface: &str,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Option<CommandOutput> {
        let lock = self.lock_for(interface);
        let _guard = lock.lock().await;
        let mut last = None;
        let binary = self.binary.to_string_lossy().into_owned();
        for attempt in 0..self.retries {
            let mut request = CommandRequest::new(&binary)
                .args(args.iter().cloned())
                .timeout(timeout);
            if let Some(stdin) = &stdin {
                request = request.stdin(stdin.clone());
            }
            let outcome = self.runner.run(request).await;
            match outcome {
                Ok(output) if output.success => return Some(output),
                Ok(output) => {
                    last = Some(output);
                }
                Err(err) => {
                    tracing::warn!("traffic-weir invocation failed: {err}");
                }
            }
            if attempt + 1 < self.retries {
                tokio::time::sleep(self.retry_delay * ((attempt + 1) as u32)).await;
            }
        }
        last
    }

    pub async fn apply(&self, request: PeerLimitRequest<'_>) -> WeirOutcome {
        if !matches!(request.protocol, "wg" | "awg") {
            return WeirOutcome {
                success: false,
                message: format!("Invalid or unsupported protocol: {}", request.protocol),
                output: None,
            };
        }
        if request.allowed_ips.trim().is_empty() {
            return WeirOutcome {
                success: false,
                message: "No allowed IPs found for peer".to_string(),
                output: None,
            };
        }
        let args = vec![
            "-interface".into(),
            request.interface.into(),
            "-peer".into(),
            request.peer.into(),
            "-upload-rate".into(),
            request.upload_rate.to_string(),
            "-download-rate".into(),
            request.download_rate.to_string(),
            "-protocol".into(),
            request.protocol.into(),
            "-scheduler".into(),
            request.scheduler.into(),
            "-allowed-ips".into(),
            request.allowed_ips.into(),
        ];
        let output = self
            .run_with_retry(request.interface, args.clone(), None, self.single_timeout)
            .await;
        interpret(
            output,
            request.interface,
            Some(request.peer),
            &[self.binary.to_string_lossy().into_owned()],
            &args,
        )
    }

    pub async fn remove(
        &self,
        interface: &str,
        protocol: &str,
        peer: &str,
        allowed_ips: &str,
        scheduler: &str,
    ) -> WeirOutcome {
        if !matches!(protocol, "wg" | "awg") {
            return WeirOutcome {
                success: false,
                message: format!("Invalid or unsupported protocol: {protocol}"),
                output: None,
            };
        }
        let args = vec![
            "-interface".into(),
            interface.into(),
            "-peer".into(),
            peer.into(),
            "-protocol".into(),
            protocol.into(),
            "-scheduler".into(),
            scheduler.into(),
            "-allowed-ips".into(),
            allowed_ips.into(),
            "-remove".into(),
        ];
        let output = self
            .run_with_retry(interface, args.clone(), None, self.single_timeout)
            .await;
        let Some(output) = output else {
            return WeirOutcome {
                success: false,
                message: "traffic-weir did not run".to_string(),
                output: None,
            };
        };
        let expected = REMOVE_SUCCESS_MSG
            .replace("{peer}", peer)
            .replace("{iface}", interface);
        if output.success && output.stdout.contains(&expected) {
            return WeirOutcome {
                success: true,
                message: expected,
                output: Some(output),
            };
        }
        interpret(
            Some(output),
            interface,
            Some(peer),
            &[self.binary.to_string_lossy().into_owned()],
            &args,
        )
    }

    /// Reapply stored rate limits for an interface with a single `-batch`
    /// invocation.  The JSON entries are fed on stdin, exactly like Python.
    pub async fn reapply_batch(
        &self,
        interface: &str,
        protocol: &str,
        entries: &[WeirEntry],
    ) -> WeirOutcome {
        if entries.is_empty() {
            return WeirOutcome {
                success: true,
                message: "No rate-limited peers to reapply".to_string(),
                output: None,
            };
        }
        if !matches!(protocol, "wg" | "awg") {
            return WeirOutcome {
                success: false,
                message: format!("Invalid or unsupported protocol: {protocol}"),
                output: None,
            };
        }
        let stdin = serde_json::to_vec(entries).unwrap_or_else(|_| b"[]".to_vec());
        let args = vec![
            "-interface".into(),
            interface.into(),
            "-protocol".into(),
            protocol.into(),
            "-batch".into(),
        ];
        let budget = Duration::from_secs(30 + entries.len() as u64 * 2);
        let timeout = budget
            .min(self.batch_timeout_cap)
            .max(Duration::from_secs(120));
        let output = self
            .run_with_retry(interface, args.clone(), Some(stdin), timeout)
            .await;
        let Some(output) = output else {
            return WeirOutcome {
                success: false,
                message: "traffic-weir did not run".to_string(),
                output: None,
            };
        };
        let expected = BATCH_SUCCESS_MSG
            .replace("{count}", &entries.len().to_string())
            .replace("{iface}", interface);
        if output.success && output.stdout.contains(&expected) {
            return WeirOutcome {
                success: true,
                message: expected,
                output: Some(output),
            };
        }
        interpret(
            Some(output),
            interface,
            None,
            &[self.binary.to_string_lossy().into_owned()],
            &args,
        )
    }

    /// Remove every qdisc configured by traffic-weir from an interface.
    pub async fn nuke(&self, interface: &str, protocol: &str) -> WeirOutcome {
        if !matches!(protocol, "wg" | "awg") {
            return WeirOutcome {
                success: false,
                message: format!("Invalid or unsupported protocol: {protocol}"),
                output: None,
            };
        }
        let args = vec![
            "-interface".to_string(),
            interface.to_string(),
            "-protocol".to_string(),
            protocol.to_string(),
            "-nuke".to_string(),
        ];
        let output = self
            .run_with_retry(interface, args.clone(), None, self.single_timeout)
            .await;
        match output {
            Some(output) if output.success => WeirOutcome {
                success: true,
                message: format!("Successfully nuked all traffic control on interface {interface}"),
                output: Some(output),
            },
            Some(output) => WeirOutcome {
                success: false,
                message: format!(
                    "Failed to nuke interface. Exit code: {}\nstdout: {}\nstderr: {}",
                    output.returncode, output.stdout, output.stderr
                ),
                output: Some(output),
            },
            None => WeirOutcome {
                success: false,
                message: "traffic-weir did not run".to_string(),
                output: None,
            },
        }
    }
}

fn interpret(
    output: Option<CommandOutput>,
    interface: &str,
    peer: Option<&str>,
    prefix: &[String],
    args: &[String],
) -> WeirOutcome {
    let Some(output) = output else {
        return WeirOutcome {
            success: false,
            message: "traffic-weir did not run".to_string(),
            output: None,
        };
    };
    let expected = peer.map(|peer| {
        SUCCESS_MSG
            .replace("{peer}", peer)
            .replace("{iface}", interface)
    });
    if output.success {
        if let Some(expected) = expected {
            if output.stdout.contains(&expected) {
                return WeirOutcome {
                    success: true,
                    message: expected,
                    output: Some(output),
                };
            }
            let message = SUCCESS_MSG
                .replace("{peer}", peer.unwrap_or_default())
                .replace("{iface}", interface);
            return WeirOutcome {
                success: true,
                message,
                output: Some(output),
            };
        }
        let message = if output.stdout.trim().is_empty() {
            "traffic-weir succeeded".to_string()
        } else {
            output.stdout.trim().to_string()
        };
        return WeirOutcome {
            success: true,
            message,
            output: Some(output),
        };
    }
    let command = prefix
        .iter()
        .chain(args.iter())
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    WeirOutcome {
        success: false,
        message: format!(
            "Failed to set rate limits. Exit code: {}\nstdout: {}\nstderr: {}\nCommand: {command}",
            output.returncode, output.stdout, output.stderr
        ),
        output: Some(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_protocol() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let controller = TrafficWeirController::default_binary(CommandRunner::new().without_sudo());
        let outcome = runtime.block_on(controller.apply(PeerLimitRequest {
            interface: "wg0",
            protocol: "openvpn",
            peer: "peer",
            upload_rate: 1,
            download_rate: 1,
            allowed_ips: "10.0.0.2/32",
            scheduler: "htb",
        }));
        assert!(!outcome.success);
        assert!(outcome.message.contains("unsupported protocol"));
    }

    #[test]
    fn serializes_entries_for_batch() {
        let entries = vec![WeirEntry {
            peer: "p1".into(),
            upload_rate: 5,
            download_rate: 10,
            allowed_ips: "10.0.0.2/32".into(),
            scheduler: "htb".into(),
        }];
        let encoded = serde_json::to_string(&entries).unwrap();
        assert!(encoded.contains("\"peer\":\"p1\""));
    }
}
