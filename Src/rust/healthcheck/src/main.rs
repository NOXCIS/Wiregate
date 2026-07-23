// healthcheck - Rust port of Src/healthcheck/healthcheck.go
//
// Checks Dashboard HTTP/HTTPS, Tor control ports (main + DNS) and
// WireGuard/AmneziaWG interfaces. Output format (text and JSON) and exit codes
// match the Go binary byte-for-byte so the caller in Docker HEALTHCHECK and
// the Python dashboard can swap binaries without noticing.

use wiregate_common::{flags, tor_proto};

use std::io::{BufReader, Write};
use std::process::{Command, ExitCode};
use std::time::Duration;

const DASHBOARD_HTTP_PORT: u16 = 80;
const DASHBOARD_HTTPS_PORT: u16 = 443;
// WireGate's dashboard commonly runs on 6060 inside the container (SSL enabled).
// Keep 80/443 for compatibility, but probe this port as well.
const DASHBOARD_HTTPS_ALT_PORT: u16 = 6060;
const TOR_CONTROL_PORT_1: u16 = 9051;
const TOR_CONTROL_PORT_2: u16 = 9054;
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct HealthCheckResult {
    service: String,
    status: String,
    message: String,
    healthy: bool,
}

fn check_port(host: &str, port: u16, timeout: Duration) -> bool {
    tor_proto::dial(host, port, timeout).is_ok()
}

fn check_http(url: &str, timeout: Duration, insecure_local_tls: bool) -> (bool, String) {
    let mut cfg = ureq::Agent::config_builder().timeout_global(Some(timeout));

    // The dashboard often uses a self-signed cert inside the container; for a localhost-only
    // health probe this is acceptable. We intentionally scope this to the caller.
    if insecure_local_tls {
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(true)
            .build();
        cfg = cfg.tls_config(tls);
    }

    let agent = cfg.build().new_agent();

    match agent.get(url).call() {
        Ok(resp) => {
            let code = resp.status().as_u16();
            if (200..400).contains(&code) {
                (true, format!("HTTP {code}"))
            } else {
                (false, format!("HTTP {code}"))
            }
        }
        Err(e) => (false, format!("Connection failed: {e}")),
    }
}

fn check_tor_control(port: u16) -> (bool, String) {
    let mut stream = match tor_proto::dial("127.0.0.1", port, SOCKET_TIMEOUT) {
        Ok(s) => s,
        Err(e) => return (false, format!("Connection failed: {e}")),
    };

    // Wrap the stream in a BufReader so PROTOCOLINFO/AUTHENTICATE replies and
    // the subsequent GETINFO reply share a single buffered reader (avoids
    // losing bytes that were read-ahead by the auth step).
    let mut reader = BufReader::new(&mut stream);
    if let Err(e) = tor_proto::cookie_authenticate(&mut reader) {
        return (false, format!("Auth failed: {e}"));
    }

    if let Err(e) = tor_proto::write_cmd(reader.get_mut(), "GETINFO version") {
        return (false, format!("Write failed: {e}"));
    }
    let reply = match tor_proto::read_reply_lines(&mut reader) {
        Ok(r) => r,
        Err(e) => return (false, format!("Read failed: {e}")),
    };
    if reply.contains("250") {
        (true, "Tor control port accessible".to_string())
    } else {
        (false, "Invalid response from Tor".to_string())
    }
}

fn count_interfaces(output: &str) -> usize {
    output
        .trim()
        .lines()
        .filter(|l| l.starts_with("interface:"))
        .count()
}

fn check_wireguard_interfaces() -> (bool, String) {
    let mut wg_ifaces: usize = 0;
    let mut awg_ifaces: usize = 0;
    let mut errors: Vec<String> = Vec::new();

    match Command::new("wg").arg("show").output() {
        Ok(o) if o.status.success() => {
            wg_ifaces = count_interfaces(&String::from_utf8_lossy(&o.stdout));
        }
        Ok(o) => {
            errors.push(format!("wg: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        Err(e) => errors.push(format!("wg: {e}")),
    }

    match Command::new("awg").arg("show").output() {
        Ok(o) if o.status.success() => {
            awg_ifaces = count_interfaces(&String::from_utf8_lossy(&o.stdout));
        }
        Ok(o) => {
            if wg_ifaces == 0 {
                errors.push(format!(
                    "awg: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
        }
        Err(e) => {
            if wg_ifaces == 0 {
                errors.push(format!("awg: {e}"));
            }
        }
    }

    let total = wg_ifaces + awg_ifaces;
    if total > 0 {
        let mut msg = format!("{total} interface(s) active");
        if wg_ifaces > 0 && awg_ifaces > 0 {
            msg.push_str(&format!(" ({wg_ifaces} wg, {awg_ifaces} awg)"));
        } else if awg_ifaces > 0 {
            msg.push_str(" (awg)");
        }
        return (true, msg);
    }

    if !errors.is_empty() {
        return (
            false,
            format!("No active interfaces found: {}", errors.join("; ")),
        );
    }
    (
        false,
        "No WireGuard or AmneziaWG interfaces found".to_string(),
    )
}

fn check_dashboard() -> HealthCheckResult {
    let http_url = format!("http://127.0.0.1:{DASHBOARD_HTTP_PORT}/");
    let (ok, msg) = check_http(&http_url, HTTP_TIMEOUT, false);
    if ok {
        return HealthCheckResult {
            service: "Dashboard (HTTP)".to_string(),
            status: "healthy".to_string(),
            message: msg,
            healthy: true,
        };
    }

    // The non-root image serves the dashboard as HTTPS on port 80, so a failed
    // cleartext probe on :80 may mean TLS rather than a dead dashboard.
    let https_on_http_url = format!("https://127.0.0.1:{DASHBOARD_HTTP_PORT}/");
    let (ok, msg) = check_http(&https_on_http_url, HTTP_TIMEOUT, true);
    if ok {
        return HealthCheckResult {
            service: "Dashboard (HTTPS)".to_string(),
            status: "healthy".to_string(),
            message: format!("{msg} (port {DASHBOARD_HTTP_PORT})"),
            healthy: true,
        };
    }

    let https_url = format!("https://127.0.0.1:{DASHBOARD_HTTPS_PORT}/");
    let (ok, msg) = check_http(&https_url, HTTP_TIMEOUT, true);
    if ok {
        return HealthCheckResult {
            service: "Dashboard (HTTPS)".to_string(),
            status: "healthy".to_string(),
            message: msg,
            healthy: true,
        };
    }

    let https_alt_url = format!("https://127.0.0.1:{DASHBOARD_HTTPS_ALT_PORT}/");
    let (ok, msg) = check_http(&https_alt_url, HTTP_TIMEOUT, true);
    if ok {
        return HealthCheckResult {
            service: "Dashboard (HTTPS)".to_string(),
            status: "healthy".to_string(),
            message: format!("{msg} (port {DASHBOARD_HTTPS_ALT_PORT})"),
            healthy: true,
        };
    }

    if check_port("127.0.0.1", DASHBOARD_HTTP_PORT, SOCKET_TIMEOUT) {
        return HealthCheckResult {
            service: "Dashboard".to_string(),
            status: "warning".to_string(),
            message: "Port listening but HTTP check failed".to_string(),
            healthy: false,
        };
    }
    if check_port("127.0.0.1", DASHBOARD_HTTPS_PORT, SOCKET_TIMEOUT) {
        return HealthCheckResult {
            service: "Dashboard".to_string(),
            status: "warning".to_string(),
            message: "Port listening but HTTPS check failed".to_string(),
            healthy: false,
        };
    }
    if check_port("127.0.0.1", DASHBOARD_HTTPS_ALT_PORT, SOCKET_TIMEOUT) {
        return HealthCheckResult {
            service: "Dashboard".to_string(),
            status: "warning".to_string(),
            message: format!("Port {DASHBOARD_HTTPS_ALT_PORT} listening but HTTPS check failed"),
            healthy: false,
        };
    }

    HealthCheckResult {
        service: "Dashboard".to_string(),
        status: "unhealthy".to_string(),
        message: format!(
            "Not responding on ports {DASHBOARD_HTTP_PORT}, {DASHBOARD_HTTPS_PORT} or {DASHBOARD_HTTPS_ALT_PORT}"
        ),
        healthy: false,
    }
}

fn check_tor_one(service: &str, port: u16) -> HealthCheckResult {
    let (ok, msg) = check_tor_control(port);
    if ok {
        return HealthCheckResult {
            service: service.to_string(),
            status: "healthy".to_string(),
            message: msg,
            healthy: true,
        };
    }
    if check_port("127.0.0.1", port, SOCKET_TIMEOUT) {
        return HealthCheckResult {
            service: service.to_string(),
            status: "warning".to_string(),
            message: "Port listening but control check failed".to_string(),
            healthy: false,
        };
    }
    HealthCheckResult {
        service: service.to_string(),
        status: "unhealthy".to_string(),
        message: msg,
        healthy: false,
    }
}

fn check_tor() -> Vec<HealthCheckResult> {
    // Authentication uses Tor's CookieAuthentication; no password parameter
    // needs to flow in from the environment. The cookie file path is
    // discovered at runtime via PROTOCOLINFO.
    vec![
        check_tor_one("Tor (Main)", TOR_CONTROL_PORT_1),
        check_tor_one("Tor (DNS)", TOR_CONTROL_PORT_2),
    ]
}

fn check_wireguard() -> HealthCheckResult {
    let (ok, msg) = check_wireguard_interfaces();
    if ok {
        HealthCheckResult {
            service: "WireGuard/AmneziaWG".to_string(),
            status: "healthy".to_string(),
            message: msg,
            healthy: true,
        }
    } else {
        HealthCheckResult {
            service: "WireGuard/AmneziaWG".to_string(),
            status: "unhealthy".to_string(),
            message: "No active interfaces".to_string(),
            healthy: false,
        }
    }
}

fn run_all_checks() -> Vec<HealthCheckResult> {
    let mut out = vec![check_dashboard()];
    out.extend(check_tor());
    out.push(check_wireguard());
    out
}

/// Emit results in the same JSON shape as Src/healthcheck/healthcheck.go:
///   {"checks":[{"service":"...","status":"...","message":"...","healthy":true},...]}
/// Keys are in a fixed order so the output is byte-identical.
fn print_results(results: &[HealthCheckResult], json: bool) -> i32 {
    if json {
        let mut out = String::from("{\"checks\":[");
        for (i, r) in results.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('{');
            out.push_str("\"service\":");
            out.push_str(&json_string(&r.service));
            out.push_str(",\"status\":");
            out.push_str(&json_string(&r.status));
            out.push_str(",\"message\":");
            out.push_str(&json_string(&r.message));
            out.push_str(",\"healthy\":");
            out.push_str(if r.healthy { "true" } else { "false" });
            out.push('}');
        }
        out.push_str("]}\n");
        let _ = std::io::stdout().write_all(out.as_bytes());
        return 0;
    }

    let mut all_healthy = true;
    for r in results {
        let icon = if !r.healthy {
            all_healthy = false;
            "✗"
        } else if r.status == "warning" {
            "⚠"
        } else {
            "✓"
        };
        println!("[{}] {}: {} - {}", icon, r.service, r.status, r.message);
    }

    if all_healthy {
        println!("\nAll health checks passed");
        0
    } else {
        println!("\nSome health checks failed");
        1
    }
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn main() -> ExitCode {
    let mut fs = flags::FlagSet::new();
    fs.bool("json", false);
    fs.bool("dashboard", false);
    fs.bool("tor", false);
    fs.bool("wireguard", false);

    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = fs.parse(argv) {
        eprintln!("{e}");
        return ExitCode::from(2);
    }

    let results = if fs.get_bool("dashboard") {
        vec![check_dashboard()]
    } else if fs.get_bool("tor") {
        check_tor()
    } else if fs.get_bool("wireguard") {
        vec![check_wireguard()]
    } else {
        run_all_checks()
    };

    let code = print_results(&results, fs.get_bool("json"));
    ExitCode::from(code as u8)
}
