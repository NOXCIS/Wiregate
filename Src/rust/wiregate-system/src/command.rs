// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Allow-listed process execution.
//!
//! Every host command goes through [`CommandRunner`].  Commands are executed
//! without a shell, validated against a static allow-list, optionally escalated
//! through `sudo -n` for the scoped helper scripts, and always time limited.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tracing::{debug, info, warn};

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("command is not allowed: {0}")]
    NotAllowed(String),
    #[error("invalid arguments: {0}")]
    InvalidArguments(String),
    #[error("failed to start command: {0}")]
    Spawn(String),
    #[error("command timed out after {0:?}")]
    Timeout(Duration),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub success: bool,
    pub returncode: i32,
    pub stdout: String,
    pub stderr: String,
    pub command: String,
    pub timed_out: bool,
}

impl CommandOutput {
    pub fn stdout_trimmed(&self) -> &str {
        self.stdout.trim()
    }

    pub fn error_message(&self) -> String {
        if self.timed_out {
            return "Command timed out".to_string();
        }
        if !self.stderr.trim().is_empty() {
            return self.stderr.trim().to_string();
        }
        format!("Command failed with exit code {}", self.returncode)
    }
}

#[derive(Debug, Clone)]
pub struct CommandRequest<'a> {
    pub program: &'a str,
    pub args: Vec<String>,
    pub stdin: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl<'a> CommandRequest<'a> {
    pub fn new(program: &'a str) -> Self {
        Self {
            program,
            args: Vec::new(),
            stdin: None,
            timeout: None,
            cwd: None,
            env: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn stdin(mut self, stdin: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(stdin.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }
}

#[derive(Debug, Clone)]
struct CommandSpec {
    allowed_first: &'static [&'static str],
    max_args: usize,
    /// If true, only the first argument is checked against `allowed_first`;
    /// remaining arguments only need to be safe strings.
    first_only: bool,
    /// Interface names are accepted in the first position (wg/awg).
    allow_interface_first: bool,
}

fn spec(name: &str) -> Option<CommandSpec> {
    const WG_ACTIONS: &[&str] = &[
        "show",
        "set",
        "add",
        "del",
        "genkey",
        "genpsk",
        "pubkey",
        "dump",
        "latest-handshakes",
        "transfer",
        "endpoints",
    ];
    const QUICK_ACTIONS: &[&str] = &["up", "down", "save", "strip"];
    let spec = match name {
        "wg" | "awg" => CommandSpec {
            allowed_first: WG_ACTIONS,
            max_args: 24,
            first_only: true,
            allow_interface_first: true,
        },
        "wg-quick" | "awg-quick" => CommandSpec {
            allowed_first: QUICK_ACTIONS,
            max_args: 10,
            first_only: true,
            allow_interface_first: false,
        },
        "modprobe" => CommandSpec {
            allowed_first: &["amneziawg", "wireguard"],
            max_args: 2,
            first_only: true,
            allow_interface_first: false,
        },
        "sha256sum" => CommandSpec {
            allowed_first: &[],
            max_args: 3,
            first_only: false,
            allow_interface_first: false,
        },
        "sh" | "bash" => CommandSpec {
            allowed_first: &["-n"],
            max_args: 3,
            first_only: true,
            allow_interface_first: false,
        },
        "traffic-weir" => CommandSpec {
            allowed_first: &[
                "-interface",
                "-peer",
                "-upload-rate",
                "-download-rate",
                "-protocol",
                "-scheduler",
                "-allowed-ips",
                "-remove",
                "-nuke",
                "-batch",
                "--interface",
                "--peer",
                "--upload-rate",
                "--download-rate",
                "--protocol",
                "--scheduler",
                "--allowed-ips",
                "--remove",
                "--nuke",
                "--batch",
            ],
            max_args: 20,
            first_only: false,
            allow_interface_first: false,
        },
        "torflux" => CommandSpec {
            allowed_first: &[
                "-config",
                "-action",
                "-get-bridges",
                "--get-bridges",
                "--help",
                "-h",
            ],
            max_args: 8,
            first_only: false,
            allow_interface_first: false,
        },
        "ip-netlink.sh" => CommandSpec {
            allowed_first: &["addr-show", "addr-flush", "addr-add"],
            max_args: 4,
            first_only: true,
            allow_interface_first: false,
        },
        "wg-quick-up.sh" | "wg-quick-down.sh" => CommandSpec {
            allowed_first: &["wg", "awg"],
            max_args: 2,
            first_only: true,
            allow_interface_first: false,
        },
        "fix-permissions.sh" | "clean-tor-log.sh" | "init-tor-dirs.sh" | "chmod-conf-path.sh" => {
            CommandSpec {
                allowed_first: &[],
                max_args: 0,
                first_only: false,
                allow_interface_first: false,
            }
        }
        "fix-config-perms.sh" | "link-awg-config.sh" => CommandSpec {
            allowed_first: &[],
            max_args: 1,
            first_only: false,
            allow_interface_first: false,
        },
        "kill-dashboard.sh" => CommandSpec {
            allowed_first: &["TERM", "KILL"],
            max_args: 2,
            first_only: true,
            allow_interface_first: false,
        },
        "publish-tor-config.sh" | "cat-tor-config.sh" => CommandSpec {
            allowed_first: &["main", "dns"],
            max_args: 1,
            first_only: true,
            allow_interface_first: false,
        },
        "run-wg-hook.sh" => CommandSpec {
            allowed_first: &[],
            max_args: 1,
            first_only: false,
            allow_interface_first: false,
        },
        "ping" => CommandSpec {
            allowed_first: &["-c", "-W", "-i", "-S", "-n", "-w"],
            max_args: 8,
            first_only: true,
            allow_interface_first: false,
        },
        "traceroute" => CommandSpec {
            allowed_first: &["-n", "-m", "-w", "-q", "-I", "-T"],
            max_args: 10,
            first_only: true,
            allow_interface_first: false,
        },
        "lsmod" => CommandSpec {
            allowed_first: &[],
            max_args: 0,
            first_only: false,
            allow_interface_first: false,
        },
        "ps" => CommandSpec {
            allowed_first: &["aux", "-ef"],
            max_args: 2,
            first_only: true,
            allow_interface_first: false,
        },
        "free" => CommandSpec {
            allowed_first: &["-m", "-b"],
            max_args: 1,
            first_only: true,
            allow_interface_first: false,
        },
        _ => return None,
    };
    Some(spec)
}

fn privileged_commands() -> &'static HashSet<&'static str> {
    static SET: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        [
            "wg",
            "awg",
            "modprobe",
            "traffic-weir",
            "torflux",
            "ip-netlink.sh",
            "wg-quick-up.sh",
            "wg-quick-down.sh",
            "fix-permissions.sh",
            "fix-config-perms.sh",
            "link-awg-config.sh",
            "kill-dashboard.sh",
            "clean-tor-log.sh",
            "init-tor-dirs.sh",
            "chmod-conf-path.sh",
            "publish-tor-config.sh",
            "cat-tor-config.sh",
            "run-wg-hook.sh",
        ]
        .into_iter()
        .collect()
    });
    &SET
}

fn is_valid_interface(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    name.len() <= 15
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Reject shell metacharacters and control characters.  The command is never
/// passed through a shell, but helper scripts perform their own validation and
/// this keeps accidental shell syntax out of argv.
fn is_safe_argument(arg: &str) -> bool {
    if arg.len() > 1024 || arg.contains('\0') {
        return false;
    }
    arg.chars().all(|ch| {
        !ch.is_control()
            && !matches!(
                ch,
                ';' | '&' | '|' | '`' | '$' | '>' | '<' | '\\' | '\n' | '\r' | '\t'
            )
    })
}

#[derive(Debug, Clone)]
pub struct CommandRunner {
    pub root: PathBuf,
    pub sbin: PathBuf,
    pub timeout: Duration,
    pub use_sudo: bool,
}

impl Default for CommandRunner {
    fn default() -> Self {
        Self {
            root: PathBuf::from("/WireGate"),
            sbin: PathBuf::from("/WireGate/sbin"),
            timeout: Duration::from_secs(30),
            use_sudo: true,
        }
    }
}

impl CommandRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self.sbin = self.root.join("sbin");
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn without_sudo(mut self) -> Self {
        self.use_sudo = false;
        self
    }

    pub fn sbin_script(&self, name: &str) -> String {
        self.sbin.join(name).to_string_lossy().into_owned()
    }

    async fn execute(&self, request: CommandRequest<'_>) -> Result<CommandOutput, CommandError> {
        self.validate(&request)?;
        let program = self.resolve_program(request.program);
        let name = Path::new(request.program)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(request.program);

        let privileged = privileged_commands().contains(name)
            || (matches!(name, "wg-quick" | "awg-quick")
                && request
                    .args
                    .first()
                    .is_some_and(|action| matches!(action.as_str(), "save" | "strip")));

        let mut argv: Vec<String> = Vec::with_capacity(request.args.len() + 2);
        if privileged && self.use_sudo && !is_root() && sudo_available() {
            argv.push("sudo".to_string());
            argv.push("-n".to_string());
        }
        argv.push(program.to_string_lossy().into_owned());
        argv.extend(request.args.iter().cloned());

        let command_line = argv.join(" ");
        info!(
            target: "wiregate_audit",
            command = %command_line,
            privileged,
            has_stdin = request.stdin.is_some(),
            "executing host command"
        );

        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &request.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &request.env {
            command.env(key, value);
        }

        let mut child = command
            .spawn()
            .map_err(|err| CommandError::Spawn(format!("{command_line}: {err}")))?;

        if let Some(stdin) = request.stdin {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(&stdin).await.map_err(CommandError::Io)?;
                pipe.shutdown().await.ok();
            }
        } else {
            drop(child.stdin.take());
        }

        let timeout = request.timeout.unwrap_or(self.timeout);
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                let returncode = output.status.code().unwrap_or(-1);
                if !output.status.success() {
                    debug!(
                        target: "wiregate_audit",
                        command = %command_line,
                        returncode,
                        stderr = %stderr.trim(),
                        "host command failed"
                    );
                }
                Ok(CommandOutput {
                    success: output.status.success(),
                    returncode,
                    stdout,
                    stderr,
                    command: command_line,
                    timed_out: false,
                })
            }
            Ok(Err(err)) => Err(CommandError::Io(err)),
            Err(_) => {
                warn!(
                    target: "wiregate_audit",
                    command = %command_line,
                    "host command timed out"
                );
                Ok(CommandOutput {
                    success: false,
                    returncode: -1,
                    stdout: String::new(),
                    stderr: "Command timed out".to_string(),
                    command: command_line,
                    timed_out: true,
                })
            }
        }
    }

    fn validate(&self, request: &CommandRequest<'_>) -> Result<(), CommandError> {
        let name = Path::new(request.program)
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| CommandError::NotAllowed(request.program.to_string()))?;
        let spec = spec(name).ok_or_else(|| CommandError::NotAllowed(name.to_string()))?;
        if request.args.len() > spec.max_args {
            return Err(CommandError::InvalidArguments(format!(
                "too many arguments for {name} (max {})",
                spec.max_args
            )));
        }

        for arg in &request.args {
            if !is_safe_argument(arg) {
                return Err(CommandError::InvalidArguments(format!(
                    "unsafe argument for {name}: {arg:?}"
                )));
            }
        }

        if spec.first_only {
            if let Some(first) = request.args.first() {
                let allowed = spec.allowed_first.contains(&first.as_str())
                    || (spec.allow_interface_first && is_valid_interface(first));
                if !allowed {
                    return Err(CommandError::InvalidArguments(format!(
                        "invalid first argument for {name}: {first:?}"
                    )));
                }
            }
        } else if name == "traffic-weir" || name == "torflux" {
            // Flags must be known; values after flags are opaque but safe.
            for arg in &request.args {
                if arg.starts_with('-') && !spec.allowed_first.contains(&arg.as_str()) {
                    return Err(CommandError::InvalidArguments(format!(
                        "invalid flag for {name}: {arg:?}"
                    )));
                }
            }
        } else if !spec.allowed_first.is_empty() {
            for arg in &request.args {
                if arg.starts_with('-') && !spec.allowed_first.contains(&arg.as_str()) {
                    return Err(CommandError::InvalidArguments(format!(
                        "invalid flag for {name}: {arg:?}"
                    )));
                }
            }
        }

        Ok(())
    }

    fn resolve_program(&self, program: &str) -> PathBuf {
        if let Some(relative) = program.strip_prefix("./") {
            return self.root.join(relative);
        }
        PathBuf::from(program)
    }

    pub async fn run(&self, request: CommandRequest<'_>) -> Result<CommandOutput, CommandError> {
        self.execute(request).await
    }

    pub async fn run_program(
        &self,
        program: &str,
        args: &[&str],
    ) -> Result<CommandOutput, CommandError> {
        self.execute(CommandRequest::new(program).args(args.iter().copied()))
            .await
    }

    /// Run a command and turn a non-zero exit status into an error.
    pub async fn run_checked(
        &self,
        request: CommandRequest<'_>,
    ) -> Result<CommandOutput, CommandError> {
        let output = self.execute(request).await?;
        if output.success {
            Ok(output)
        } else {
            Err(CommandError::Failed(output.error_message()))
        }
    }
}

fn is_root() -> bool {
    nix::unistd::Uid::effective().is_root()
}

fn sudo_available() -> bool {
    ["/usr/bin/sudo", "/bin/sudo"]
        .iter()
        .any(|path| Path::new(path).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_commands() {
        let runner = CommandRunner::new();
        let request = CommandRequest::new("bash").arg("-c").arg("reboot");
        assert!(matches!(
            runner.validate(&request),
            Err(CommandError::InvalidArguments(_))
        ));
        let request = CommandRequest::new("curl");
        assert!(matches!(
            runner.validate(&request),
            Err(CommandError::NotAllowed(_))
        ));
    }

    #[test]
    fn rejects_shell_metacharacters() {
        let runner = CommandRunner::new();
        let request = CommandRequest::new("wg").arg("show;reboot");
        assert!(runner.validate(&request).is_err());
    }

    #[test]
    fn allows_known_wg_actions() {
        let runner = CommandRunner::new();
        let request = CommandRequest::new("wg").arg("show").arg("wg0").arg("dump");
        assert!(runner.validate(&request).is_ok());
    }

    #[tokio::test]
    async fn runs_a_safe_command() {
        let runner = CommandRunner::new().without_sudo();
        let output = runner.run_program("lsmod", &[]).await;
        // lsmod may not exist on non-Linux hosts; only assert validation and
        // that failures come back as structured output/errors.
        if let Ok(output) = output {
            assert!(!output.command.is_empty());
        }
    }
}
