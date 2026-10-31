// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Validation and persistence of `iptable-rules` hook scripts.
//!
//! The validator is a direct port of `HookScriptValidator.py`; the same
//! allow-list gates write access so a compromised dashboard session cannot
//! turn hook editing into arbitrary root execution.

use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::command::CommandRunner;
use crate::error::{Result, SystemError};

const ALLOWED_VARIABLE_NAMES: &[&str] = &[
    "WIREGUARD_INTERFACE",
    "WIREGUARD_LAN",
    "MASQUERADE_INTERFACE",
    "DNS_SERVER",
    "DNS_UDP_PORT",
    "CHAIN_NAME",
    "PROXY",
    "PROXY_PORT",
    "_SCRIPT",
    "SCRIPT_DIR",
    "NET",
];

static FORBIDDEN_METACHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[;&|`]|\$\(|\$\{|\$\w*[({]|>|<|>>|<<").expect("valid regex"));

static IPT_CMD_RE: LazyLock<Regex> = LazyLock::new(|| {
    const IPT_TABLES: &str = r"(?:nat|filter|mangle|raw|security)";
    const IPT_TARGETS: &str = r"(?:ACCEPT|DROP|RETURN|MASQUERADE|DNAT|SNAT|LOG|REJECT)";
    const IFACE: &str = r"[A-Za-z][A-Za-z0-9_-]{0,14}";
    const IP_ADDR: &str = r"(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?)";
    const IP_RANGE: &str = r"(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?(?:,[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?)*)";
    const PORT: &str = r"[0-9]{1,5}";
    const PROTO: &str = r"(?:tcp|udp|icmp|esp|ah|sctp|all)";
    const MODULES: &str = r"(?:conntrack|multiport|state|tcp|udp|comment|addrtype|mac|mark|owner|limit|recent|string|time|connmark|connbytes|hashlimit|set)";
    let patterns: Vec<String> = vec![
        format!(r"-t[ \t]+{IPT_TABLES}"),
        r"-[ADIFNXP]".to_string(),
        r"(?:POSTROUTING|PREROUTING|FORWARD|INPUT|OUTPUT)".to_string(),
        r"!".to_string(),
        format!(r"-j[ \t]+{IPT_TARGETS}"),
        r"-j[ \t]+\$CHAIN_NAME".to_string(),
        format!(r"-[io][ \t]+{IFACE}"),
        r"-[io][ \t]+\$WIREGUARD_INTERFACE".to_string(),
        r"-[io][ \t]+\$MASQUERADE_INTERFACE".to_string(),
        r"-[io][ \t]+lo".to_string(),
        format!(r"-[sd][ \t]+{IP_ADDR}"),
        format!(r"-[sd][ \t]+{IP_RANGE}"),
        r"-[sd][ \t]+\$WIREGUARD_LAN".to_string(),
        r"-[sd][ \t]+\$DNS_SERVER".to_string(),
        r"-[sd][ \t]+\$PROXY".to_string(),
        r"-[sd][ \t]+\$NET".to_string(),
        r"--to-destination[ \t]+\$PROXY:\$PROXY_PORT".to_string(),
        format!(r"--to-destination[ \t]+\$DNS_SERVER:{PORT}"),
        format!(r"-p[ \t]+{PROTO}"),
        format!(r"--dport[ \t]+{PORT}"),
        r"--dports[ \t]+[0-9]{1,5}(?:,[0-9]{1,5})*".to_string(),
        format!(r"-m[ \t]+{MODULES}"),
        r"--ctstate[ \t]+(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED|UNTRACKED)(?:,(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED|UNTRACKED))*".to_string(),
        r"--state[ \t]+(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED)(?:,(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED))*".to_string(),
        r"--tcp-flags[ \t]+(?:FIN,SYN,RST,ACK[ \t]+SYN|SYN[ \t]+SYN|ALL[ \t]+NONE|ALL[ \t]+ALL|ACK,FIN[ \t]+ACK,FIN|ACK,RST[ \t]+ACK,RST)".to_string(),
        r"\$CHAIN_NAME".to_string(),
        r"\$WIREGUARD_INTERFACE".to_string(),
        r"\$WIREGUARD_LAN".to_string(),
        r"\$MASQUERADE_INTERFACE".to_string(),
        r"\$DNS_SERVER".to_string(),
        r"\$PROXY".to_string(),
        r"\$PROXY_PORT".to_string(),
        r"\$DNS_UDP_PORT".to_string(),
        r"\$NET".to_string(),
    ];
    let token = format!("(?:{})", patterns.join("|"));
    Regex::new(&format!(r"^(iptables|ip6tables)\s+(({token})\s*)+$")).expect("valid regex")
});

static IP_SAFE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^ip\s+-4\s+addr\s+show\s+(?:scope\s+global\s*)?(?:\|\s*[a-zA-Z0-9_./\s'\"$-]+)*$"#,
    )
    .expect("valid regex")
});

static FOR_NET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^for\s+NET\s+in\s+([0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?(?:\s+[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?)*)\s*;\s*do$",
    )
    .expect("valid regex")
});

static SOURCE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(?:source|\.)\s+["']?([^;&|`<>]*\.sh)["']?\s*$"#).expect("valid regex")
});

static VAR_ASSIGN_RE: LazyLock<Regex> = LazyLock::new(|| {
    let mut names: Vec<&str> = ALLOWED_VARIABLE_NAMES.to_vec();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    let joined = names
        .iter()
        .map(|name| regex::escape(name))
        .collect::<Vec<_>>()
        .join("|");
    Regex::new(&format!(
        r#"^({joined})=(?:[a-zA-Z0-9._/:-]+|"[^"]*"|'[^']*')$"#
    ))
    .expect("valid regex")
});

static DONE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^done$").expect("valid regex"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookValidation {
    pub ok: bool,
    pub reason: String,
    pub line: usize,
}

impl HookValidation {
    fn allowed() -> Self {
        Self {
            ok: true,
            reason: String::new(),
            line: 0,
        }
    }

    fn rejected(line: usize, reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            reason: reason.into(),
            line,
        }
    }
}

/// Validate a hook script with the same grammar as the Python validator.
pub fn validate_hook_script(content: &str, iptables_root: &Path) -> HookValidation {
    if content.trim().is_empty() {
        return HookValidation::rejected(0, "Script content is empty");
    }

    let root = canonical_or_lexical(iptables_root);
    let mut logical_lines: Vec<String> = Vec::new();
    let mut buffer = String::new();
    for raw in content.lines() {
        let stripped = raw.trim_end();
        if let Some(prefix) = stripped.strip_suffix('\\') {
            buffer.push_str(prefix);
            buffer.push(' ');
        } else {
            buffer.push_str(stripped);
            logical_lines.push(std::mem::take(&mut buffer));
        }
    }
    if !buffer.is_empty() {
        logical_lines.push(buffer);
    }

    for (index, line) in logical_lines.iter().enumerate() {
        let line_no = index + 1;
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let stripped = line.trim_start();

        if VAR_ASSIGN_RE.is_match(stripped) {
            continue;
        }

        if let Some(captures) = SOURCE_RE.captures(stripped) {
            let mut target = captures[1].to_string();
            target = target.replace("${_SCRIPT%/*}", "PLACEHOLDER_DIR");
            target = target.replace("$_SCRIPT", "PLACEHOLDER_DIR");
            target = target.replace("$SCRIPT_DIR", "PLACEHOLDER_DIR");
            let mut target = target.trim().trim_matches('/').to_string();
            if target.is_empty() || target == "PLACEHOLDER_DIR" {
                return HookValidation::rejected(
                    line_no,
                    "source path is empty after variable expansion",
                );
            }
            if !target.starts_with("PLACEHOLDER_DIR") {
                target = format!("PLACEHOLDER_DIR/{target}");
            }
            let relative = target.replace("PLACEHOLDER_DIR", "sub");
            let candidate = lexical_normalize(&root.join(relative));
            if !candidate.starts_with(&root) {
                return HookValidation::rejected(
                    line_no,
                    format!(
                        "source target resolves outside iptable-rules: {}",
                        candidate.display()
                    ),
                );
            }
            continue;
        }

        if FOR_NET_RE.is_match(stripped) || DONE_RE.is_match(stripped) {
            continue;
        }

        if IPT_CMD_RE.is_match(stripped) || IP_SAFE_RE.is_match(stripped) {
            continue;
        }

        if line_no == 1 && stripped.starts_with("#!") {
            continue;
        }

        if FORBIDDEN_METACHARS.is_match(stripped) {
            return HookValidation::rejected(
                line_no,
                format!(
                    "contains forbidden shell metacharacters: {}",
                    truncate(stripped, 80)
                ),
            );
        }

        return HookValidation::rejected(
            line_no,
            format!("disallowed command or pattern: {}", truncate(stripped, 80)),
        );
    }

    HookValidation::allowed()
}

pub fn ensure_valid_hook(content: &str, iptables_root: &Path) -> Result<()> {
    let validation = validate_hook_script(content, iptables_root);
    if validation.ok {
        Ok(())
    } else {
        Err(SystemError::HookRejected {
            reason: validation.reason,
            line: validation.line,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookKind {
    PreUp,
    PostUp,
    PreDown,
    PostDown,
}

impl HookKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HookKind::PreUp => "PreUp",
            HookKind::PostUp => "PostUp",
            HookKind::PreDown => "PreDown",
            HookKind::PostDown => "PostDown",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            HookKind::PreUp => "preup.sh",
            HookKind::PostUp => "postup.sh",
            HookKind::PreDown => "predown.sh",
            HookKind::PostDown => "postdown.sh",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HookStore {
    pub root: PathBuf,
    pub runner: CommandRunner,
}

impl HookStore {
    pub fn new(root: impl Into<PathBuf>, runner: CommandRunner) -> Self {
        Self {
            root: root.into(),
            runner,
        }
    }

    pub fn script_path(&self, config: &str, kind: HookKind) -> PathBuf {
        self.root.join(config).join(kind.filename())
    }

    pub async fn write(&self, config: &str, kind: HookKind, content: &str) -> Result<PathBuf> {
        wiregate_domain::validate::validate_interface_name(config)
            .map_err(|err| SystemError::Validation(err.to_string()))?;
        ensure_valid_hook(content, &self.root)?;
        let dir = self.root.join(config);
        tokio::fs::create_dir_all(&dir).await?;
        let path = dir.join(kind.filename());
        let body = if content.trim().is_empty() {
            "#!/bin/bash\n\n".to_string()
        } else {
            content.to_string()
        };
        crate::fsutil::atomic_write(&path, body.as_bytes()).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(0o755);
            tokio::fs::set_permissions(&path, permissions).await?;
        }
        Ok(path)
    }

    pub async fn read(&self, config: &str, kind: HookKind) -> Result<Option<String>> {
        let path = self.script_path(config, kind);
        match tokio::fs::read_to_string(&path).await {
            Ok(content) => Ok(Some(content)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(SystemError::Io(err)),
        }
    }

    pub async fn delete(&self, config: &str, kind: HookKind) -> Result<bool> {
        let path = self.script_path(config, kind);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(SystemError::Io(err)),
        }
    }

    pub async fn syntax_check(&self, path: &Path) -> Result<()> {
        self.runner
            .run_checked(
                crate::command::CommandRequest::new("sh")
                    .arg("-n")
                    .arg(path.to_string_lossy().into_owned()),
            )
            .await
            .map_err(SystemError::from)?;
        Ok(())
    }

    pub async fn run(&self, path: &Path) -> Result<String> {
        let root = canonical_or_lexical(&self.root);
        let candidate = canonical_or_lexical(path);
        if !candidate.starts_with(&root) {
            return Err(SystemError::Validation(
                "hook script is outside iptable-rules".to_string(),
            ));
        }
        self.syntax_check(&candidate).await?;
        let output = self
            .runner
            .run_checked(
                crate::command::CommandRequest::new(&self.runner.sbin_script("run-wg-hook.sh"))
                    .arg(candidate.to_string_lossy().into_owned()),
            )
            .await
            .map_err(SystemError::from)?;
        Ok(output.stdout)
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.len() <= max {
        value.to_string()
    } else {
        format!("{}...", &value[..max])
    }
}

fn canonical_or_lexical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                output.pop();
            }
            Component::CurDir => {}
            other => output.push(other.as_os_str()),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/WireGate/iptable-rules";

    #[test]
    fn accepts_shipped_style_scripts() {
        let script = r#"#!/bin/sh
WIREGUARD_INTERFACE=wg0
WIREGUARD_LAN=10.0.0.0/24
iptables -t nat -A POSTROUTING -s $WIREGUARD_LAN -o eth0 -j MASQUERADE
iptables -A FORWARD -i wg0 -j ACCEPT
"#;
        assert!(validate_hook_script(script, Path::new(ROOT)).ok);
    }

    #[test]
    fn rejects_arbitrary_commands() {
        let validation = validate_hook_script("#!/bin/sh\ncurl http://evil\n", Path::new(ROOT));
        assert!(!validation.ok);
        assert_eq!(validation.line, 2);
    }

    #[test]
    fn rejects_source_escape() {
        let validation = validate_hook_script(
            "source \"$SCRIPT_DIR/../../etc/passwd.sh\"\n",
            Path::new(ROOT),
        );
        assert!(!validation.ok);
    }

    #[test]
    fn accepts_relative_source_inside_tree() {
        let validation = validate_hook_script(
            "source \"$SCRIPT_DIR/../_postup_base.sh\"\n",
            Path::new(ROOT),
        );
        assert!(validation.ok, "{validation:?}");
    }

    #[test]
    fn rejects_command_substitution() {
        let validation = validate_hook_script("iptables -A INPUT -j $(reboot)\n", Path::new(ROOT));
        assert!(!validation.ok);
    }

    #[test]
    fn accepts_for_net_loop() {
        let script =
            "for NET in 10.0.0.0/8 192.168.0.0/16; do\nip -4 addr show | grep wg0\n done\n";
        // ` done` is indented; the Python validator strips leading whitespace.
        let validation = validate_hook_script(script, Path::new(ROOT));
        assert!(validation.ok, "{validation:?}");
    }
}
