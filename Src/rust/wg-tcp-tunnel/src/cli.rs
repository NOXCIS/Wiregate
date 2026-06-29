//! Command-line arguments.
//!
//! Flags mirror `Src/wg-tcp-tunnel/src/main.cpp` so `WgTcpTunnelManager.py`
//! and any existing systemd/runit templates keep working unchanged.
//!
//! Verbosity is expressed by two counters (`-v`/`-q`) rather than a single
//! level flag, matching the C++ binary's behaviour.

use std::env;
use std::net::SocketAddr;
use std::str::FromStr;

use clap::{ArgAction, Parser, ValueEnum};

/// Default per-source TCP connection cap in the udp2tcp client pool.
pub const DEFAULT_MAX_CONNECTIONS: usize = 100;
/// Default per-source bounded send queue depth.
pub const DEFAULT_MAX_QUEUE_SIZE: usize = 1000;
/// Idle timeout before a per-source connection is reaped (seconds). Matches
/// `CONNECTION_IDLE_TIMEOUT` in `udp2tcp.h`.
pub const CONNECTION_IDLE_TIMEOUT_SECS: u64 = 120;

#[derive(Clone, Debug, ValueEnum, PartialEq, Eq)]
pub enum LogFormat {
    /// Default human-readable output (stderr).
    Text,
    /// Structured JSON lines on stderr.
    Json,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = env!("CARGO_PKG_NAME"),
    version = env!("CARGO_PKG_VERSION"),
    about = "WireGuard UDP-over-TCP tunnel (Rust)",
    long_about = None,
)]
pub struct Cli {
    /// Increase verbosity. May be repeated (`-vv`, `-vvv`).
    #[arg(short = 'v', long = "verbose", action = ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Decrease verbosity. May be repeated (`-qq`).
    #[arg(short = 'q', long = "quiet", action = ArgAction::Count, global = true)]
    pub quiet: u8,

    /// Source TCP address and port (server mode listen address).
    #[arg(short = 'T', long = "src-tcp")]
    pub src_tcp: Option<SocketAddr>,

    /// Destination UDP address and port. May be given multiple times to enable
    /// routing mode (the first 2 bytes on the TCP session select the UDP
    /// destination by port).
    #[arg(short = 'u', long = "dst-udp")]
    pub dst_udp: Vec<SocketAddr>,

    /// Source UDP address and port (client mode listen address).
    #[arg(short = 'U', long = "src-udp")]
    pub src_udp: Option<SocketAddr>,

    /// Destination TCP address and port (client mode target).
    #[arg(short = 't', long = "dst-tcp")]
    pub dst_tcp: Option<SocketAddr>,

    /// Enable TCP keep-alive on the peer socket; optional argument is the
    /// idle time in seconds (default 120). Use `--tcp-keep-alive=0` or omit
    /// to disable.
    #[arg(
        long = "tcp-keep-alive",
        num_args = 0..=1,
        default_missing_value = "120",
        value_name = "SECS"
    )]
    pub tcp_keep_alive: Option<u32>,

    /// Maximum concurrent per-source TCP connections (udp2tcp side).
    #[arg(long = "max-connections", env = "MAX_CONNECTIONS")]
    pub max_connections: Option<usize>,

    /// 2-byte routing identifier (UDP port) sent at connection start when
    /// talking to a server in routing mode.
    #[arg(short = 'r', long = "routing-id")]
    pub routing_id: Option<u16>,

    /// Enable TLS. Requires `--tls-cert`/`--tls-key` for server mode.
    #[arg(short = 'S', long = "tls")]
    pub tls: bool,

    /// Server certificate chain file (PEM).
    #[arg(long = "tls-cert")]
    pub tls_cert: Option<String>,

    /// Server private key file (PEM).
    #[arg(long = "tls-key")]
    pub tls_key: Option<String>,

    /// CA certificate bundle for peer verification (PEM).
    #[arg(long = "tls-ca")]
    pub tls_ca: Option<String>,

    /// Disable peer certificate verification (name + chain checks).
    #[arg(long = "tls-no-verify")]
    pub tls_no_verify: bool,

    /// Allow self-signed server certs on the client side. Certificate chain
    /// validation still applies, but the leaf may be trusted anchor-less.
    #[arg(long = "tls-allow-self-signed")]
    pub tls_allow_self_signed: bool,

    /// Skip ALL TLS verification (client). INSECURE - testing only.
    #[arg(long = "tls-skip-verification")]
    pub tls_skip_verification: bool,

    /// Enable WebSocket transport.
    #[arg(short = 'W', long = "web-socket")]
    pub web_socket: bool,

    /// Extra WebSocket request/response header `Name: value`. Repeatable.
    #[arg(short = 'H', long = "web-socket-header")]
    pub web_socket_header: Vec<String>,

    /// Output format for tracing messages.
    #[arg(long = "log-format", value_enum, default_value = "text")]
    pub log_format: LogFormat,
}

impl Cli {
    /// Parse env + argv. Also runs the C++-style "recover the raw hostname
    /// from `--dst-tcp=`" step so TLS SNI can be set even after the endpoint
    /// was resolved to an IP.
    pub fn parse_with_extras() -> (Cli, Option<String>) {
        let argv: Vec<String> = env::args().collect();
        let cli = Cli::parse();
        let dst_tcp_hostname = extract_dst_tcp_hostname(&argv);
        (cli, dst_tcp_hostname)
    }

    pub fn verbose_count(&self) -> i32 {
        i32::from(self.verbose) - i32::from(self.quiet)
    }

    pub fn is_server(&self) -> bool {
        self.src_tcp.is_some() && !self.dst_udp.is_empty()
    }

    pub fn is_client(&self) -> bool {
        self.src_udp.is_some() && self.dst_tcp.is_some()
    }

    pub fn routing_enabled(&self) -> bool {
        self.dst_udp.len() > 1
    }
}

/// Recover the raw hostname from the original `--dst-tcp` argv entry.
///
/// Mirrors `main.cpp:260-288`: the endpoint parser resolves DNS immediately
/// so we lose the original string; this reparses the argv preserving whatever
/// the user literally typed so TLS SNI / hostname verification has something
/// to bind to. IPv6 bracket form is stripped.
pub fn extract_dst_tcp_hostname(argv: &[String]) -> Option<String> {
    let mut i = 1;
    while i < argv.len() {
        let arg = &argv[i];
        let value = if let Some(v) = arg.strip_prefix("--dst-tcp=") {
            Some(v.to_string())
        } else if (arg == "--dst-tcp" || arg == "-t") && i + 1 < argv.len() {
            Some(argv[i + 1].clone())
        } else {
            None
        };

        if let Some(v) = value {
            if let Some(pos) = v.rfind(':') {
                let mut host = v[..pos].to_string();
                if host.starts_with('[') && host.ends_with(']') && host.len() >= 2 {
                    host = host[1..host.len() - 1].to_string();
                }
                return Some(host);
            }
        }
        i += 1;
    }
    None
}

/// Split an HTTP-style `Name: value` header string. The C++ code trims
/// leading spaces from the value.
pub fn parse_http_header(s: &str) -> Result<(String, String), String> {
    let pos = s
        .find(':')
        .ok_or_else(|| format!("invalid header (missing ':'): {s}"))?;
    let name = s[..pos].to_string();
    let value = s[pos + 1..].trim_start().to_string();
    if name.is_empty() {
        return Err(format!("empty header name: {s}"));
    }
    Ok((name, value))
}

/// Parse a comma-separated list of CPU indices (used by
/// `WG_TCP_TUNNEL_CPU_AFFINITY`).
pub fn parse_cpu_affinity(s: &str) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for tok in s.split(',') {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        let cpu = usize::from_str(tok).map_err(|_| format!("invalid CPU index: {tok}"))?;
        out.push(cpu);
    }
    Ok(out)
}

/// Parse a boolean ENV flag the way the C++ does (`ENABLE_WARMUP`):
/// accepted truthy values are `1`, `true`, `yes` (case-insensitive).
pub fn env_truthy(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_dst_tcp_hostname_long_eq() {
        let argv = vec![
            "wg-tcp-tunnel".into(),
            "--dst-tcp=example.com:443".into(),
        ];
        assert_eq!(extract_dst_tcp_hostname(&argv).as_deref(), Some("example.com"));
    }

    #[test]
    fn extract_dst_tcp_hostname_short_split() {
        let argv = vec![
            "wg-tcp-tunnel".into(),
            "-t".into(),
            "1.2.3.4:51820".into(),
        ];
        assert_eq!(extract_dst_tcp_hostname(&argv).as_deref(), Some("1.2.3.4"));
    }

    #[test]
    fn extract_dst_tcp_hostname_ipv6_brackets() {
        let argv = vec![
            "wg-tcp-tunnel".into(),
            "--dst-tcp=[2001:db8::1]:443".into(),
        ];
        assert_eq!(
            extract_dst_tcp_hostname(&argv).as_deref(),
            Some("2001:db8::1")
        );
    }

    #[test]
    fn parse_http_header_trims_spaces() {
        let (n, v) = parse_http_header("X-Hdr:   value ").unwrap();
        assert_eq!(n, "X-Hdr");
        assert_eq!(v, "value ");
    }

    #[test]
    fn parse_http_header_errors_on_missing_colon() {
        assert!(parse_http_header("oops").is_err());
    }

    #[test]
    fn env_truthy_accepts_common_values() {
        assert!(env_truthy("1"));
        assert!(env_truthy("true"));
        assert!(env_truthy("True"));
        assert!(env_truthy("YES"));
        assert!(!env_truthy("0"));
        assert!(!env_truthy("no"));
        assert!(!env_truthy("off"));
    }

    #[test]
    fn parse_cpu_affinity_skips_empties() {
        assert_eq!(parse_cpu_affinity("0,2,4").unwrap(), vec![0, 2, 4]);
        assert_eq!(parse_cpu_affinity("1, 3,").unwrap(), vec![1, 3]);
        assert!(parse_cpu_affinity("1,x").is_err());
    }
}
