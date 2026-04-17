// torflux - Rust port of Src/torflux/torflux.go.
//
// CLI:
//   -config main|dns       (selects control port + torrc path for -action)
//   -action start|stop|hup|newnym
//   -get-bridges obfs4|webtunnel   (short-circuits before VANGUARD check)
//
// Exit codes and log-file contents match the Go binary. VANGUARD env is
// required for every action except -get-bridges.

mod bridges;
mod control;
mod flags;
mod go_log;
mod tor_proto;

use std::process::{Command, ExitCode, Stdio};

use crate::control::{send_halt, send_hup, send_newnym, CONTROL_PORT_DNS, CONTROL_PORT_MAIN};
use crate::go_log::log_message;

fn start_tor(config_path: &str) -> bool {
    // Background spawn: we intentionally do not wait. Stdout/stderr go to
    // /dev/null so the child does not hold this process's TTY; the log file
    // captures the success/failure of the fork.
    match Command::new("tor")
        .arg("-f")
        .arg(config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => {
            log_message(
                &format!("[TOR-FLUX] Started Tor with config {config_path}"),
                false,
                true,
            );
            true
        }
        Err(e) => {
            log_message(
                &format!("[TOR-FLUX] [ERROR] Failed to start Tor with config {config_path}: {e}"),
                false,
                true,
            );
            false
        }
    }
}

fn refresh_circuit(port: u16, password: &str) {
    match send_newnym(port, password) {
        Ok(status) => {
            log_message("[TOR-FLUX] Current Circuit Status:", false, false);
            log_message(&status, false, false);
            log_message(
                "[TOR-FLUX] New Tor Circuits Requested Successfully.",
                false,
                false,
            );
        }
        Err(e) => {
            log_message(&format!("[TOR-FLUX] [ERROR] {e}"), false, false);
        }
    }
}

fn resolve_config(config_type: &str) -> Option<(u16, &'static str)> {
    match config_type.to_ascii_lowercase().as_str() {
        "main" => Some((CONTROL_PORT_MAIN, "/etc/tor/torrc")),
        "dns" => Some((CONTROL_PORT_DNS, "/etc/tor/dnstorrc")),
        _ => None,
    }
}

fn run() -> i32 {
    let mut fs = flags::FlagSet::new();
    fs.string("config", "");
    fs.string("action", "");
    fs.string("get-bridges", "");

    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = fs.parse(argv) {
        eprintln!("{e}");
        return 2;
    }

    let get_bridges = fs.get_string("get-bridges");
    if !get_bridges.is_empty() {
        let transport = get_bridges.to_ascii_lowercase();
        if transport != "obfs4" && transport != "webtunnel" {
            eprintln!("[TOR-FLUX] [ERROR] Invalid transport type. Use 'obfs4' or 'webtunnel'.");
            return 1;
        }
        return match bridges::fetch_bridges(&transport) {
            Ok(lines) => {
                print!("{lines}");
                0
            }
            Err(e) => {
                eprintln!("[TOR-FLUX] [ERROR] {e}");
                1
            }
        };
    }

    let password = std::env::var("VANGUARD").unwrap_or_default();
    if password.is_empty() {
        log_message(
            "[TOR-FLUX] [ERROR] Tor control port password (VANGUARD) is not set or empty.",
            false,
            true,
        );
        return 1;
    }

    let action = fs.get_string("action");
    if !action.is_empty() {
        let cfg = fs.get_string("config");
        let (port, config_path) = match resolve_config(&cfg) {
            Some(v) => v,
            None => {
                log_message(
                    "[TOR-FLUX] [ERROR] Invalid config type. Use 'main' or 'dns'.",
                    false,
                    true,
                );
                return 1;
            }
        };

        return match action.to_ascii_lowercase().as_str() {
            "start" => {
                if start_tor(config_path) {
                    0
                } else {
                    1
                }
            }
            "stop" => match send_halt(port, &password) {
                Ok(()) => {
                    log_message(
                        &format!(
                            "[TOR-FLUX] Tor process on port {port} stopped successfully"
                        ),
                        false,
                        true,
                    );
                    0
                }
                Err(e) => {
                    log_message(&format!("[TOR-FLUX] [ERROR] {e}"), false, true);
                    1
                }
            },
            "hup" => match send_hup(port, &password) {
                Ok(()) => {
                    log_message("[TOR-FLUX] HUP signal sent successfully", false, true);
                    0
                }
                Err(e) => {
                    log_message(&format!("[TOR-FLUX] [ERROR] {e}"), false, false);
                    1
                }
            },
            "newnym" => {
                refresh_circuit(port, &password);
                0
            }
            _ => {
                log_message(
                    "[TOR-FLUX] [ERROR] Invalid action. Use 'start', 'stop', 'hup', or 'newnym'.",
                    false,
                    true,
                );
                1
            }
        };
    }

    // Default behaviour: refresh circuits on both control ports.
    log_message("[TOR-FLUX] Starting Tor circuit refresh...", false, true);
    refresh_circuit(CONTROL_PORT_MAIN, &password);
    refresh_circuit(CONTROL_PORT_DNS, &password);
    log_message("[TOR-FLUX] Tor circuit refresh completed.", true, true);
    0
}

fn main() -> ExitCode {
    ExitCode::from(run() as u8)
}
