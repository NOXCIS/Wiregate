// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// traffic-weir CLI entry point. Mirrors the control flow of
// Src/traffic_weir/main.go byte-for-byte so existing call sites in
// other WireGate crates and the sudoers allowlist do not need to change.

use std::panic::{self, AssertUnwindSafe};
use std::process::{Command, ExitCode};

use traffic_weir::config::{ifb_dev, set_scheduler_type, supports_64bit, TC_PATH};
use traffic_weir::peer_ops;
use traffic_weir::scheduler::FilterInfo;
use traffic_weir::{flags, go_log, logf, qdisc, scheduler, validators};

fn parse_i64(raw: &str, name: &str) -> Result<i64, String> {
    if raw.is_empty() {
        return Ok(0);
    }
    raw.parse::<i64>()
        .map_err(|e| format!("invalid value for -{name}: {e}"))
}

struct ParsedArgs {
    iface: String,
    peer_key: String,
    upload_rate: i64,
    download_rate: i64,
    upload_rate_original: i64,
    download_rate_original: i64,
    protocol: String,
    remove: bool,
    nuke: bool,
    allowed_ips_raw: String,
    scheduler: String,
    batch: bool,
}

fn parse_argv(argv: Vec<String>) -> Result<ParsedArgs, String> {
    let mut fs = flags::FlagSet::new();
    fs.string("interface", "");
    fs.string("peer", "");
    fs.string("upload-rate", "0");
    fs.string("download-rate", "0");
    fs.string("protocol", "wg");
    fs.bool("remove", false);
    fs.bool("nuke", false);
    fs.string("scheduler", "hfsc");
    fs.string("allowed-ips", "");
    fs.bool("batch", false);
    fs.parse(argv)?;

    let upload_rate = parse_i64(&fs.get_string("upload-rate"), "upload-rate")?;
    let download_rate = parse_i64(&fs.get_string("download-rate"), "download-rate")?;

    Ok(ParsedArgs {
        iface: fs.get_string("interface"),
        peer_key: fs.get_string("peer"),
        upload_rate,
        download_rate,
        upload_rate_original: upload_rate,
        download_rate_original: download_rate,
        protocol: fs.get_string("protocol"),
        remove: fs.get_bool("remove"),
        nuke: fs.get_bool("nuke"),
        allowed_ips_raw: fs.get_string("allowed-ips"),
        scheduler: fs.get_string("scheduler"),
        batch: fs.get_bool("batch"),
    })
}

fn run() -> i32 {
    if let Err(e) = go_log::init() {
        eprintln!("Failed to initialize logger: {e}");
        return 1;
    }
    logf!("Starting traffic-weir...");

    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_argv(argv) {
        Ok(a) => a,
        Err(e) => {
            logf!("ERROR: {}", e);
            return 1;
        }
    };

    let iface_for_cleanup = args.iface.clone();
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_inner(args)));

    match result {
        Ok(rc) => rc,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic>".to_string()
            };
            logf!("FATAL: Recovered from panic: {}", msg);
            cleanup_on_error(&iface_for_cleanup);
            1
        }
    }
}

fn run_inner(args: ParsedArgs) -> i32 {
    if let Err(e) = validators::validate_scheduler(&args.scheduler) {
        logf!("ERROR: {}", e);
        return 1;
    }
    set_scheduler_type(&args.scheduler);

    let iface_validated = if !args.iface.is_empty() {
        match validators::InterfaceName::try_from(args.iface.as_str()) {
            Ok(v) => Some(v),
            Err(e) => {
                logf!("ERROR: {}", e);
                return 1;
            }
        }
    } else {
        None
    };

    if !args.peer_key.is_empty() {
        if let Err(e) = validators::PeerId::try_from(args.peer_key.as_str()) {
            logf!("ERROR: {}", e);
            return 1;
        }
    }

    if args.nuke {
        let iface = match iface_validated.as_ref() {
            Some(v) => v,
            None => {
                logf!("ERROR: interface flag is required for nuke operation");
                return 1;
            }
        };
        if let Err(e) = qdisc::nuke_interface(iface) {
            logf!("ERROR: Failed to nuke interface {}: {}", iface, e);
            return 1;
        }
        logf!(
            "Successfully nuked all traffic control on interface {}",
            iface
        );
        return 0;
    }

    if args.batch {
        let iface = match iface_validated.as_ref() {
            Some(v) => v,
            None => {
                logf!("ERROR: interface flag is required for batch operation");
                return 1;
            }
        };
        if args.protocol.is_empty() {
            logf!("ERROR: protocol flag is required for batch operation");
            return 1;
        }
        if let Err(e) = validators::validate_protocol(&args.protocol) {
            logf!("ERROR: {}", e);
            return 1;
        }
        if which(TC_PATH).is_none() {
            logf!(
                "ERROR: tc command not found at {}. Please install iproute2.",
                TC_PATH
            );
            return 1;
        }
        let stdin_json = read_stdin_json();
        return peer_ops::run_batch(iface, &args.protocol, &stdin_json);
    }

    scheduler::init_64bit_support();
    if supports_64bit() {
        logf!("System supports 64-bit rate limits");
    } else {
        logf!("System does not support 64-bit rate limits");
    }

    let caps = scheduler::get_system_capabilities();
    logf!(
        "System capabilities: 64-bit rates: {}, max rate: {} Kbps, scheduler: {}",
        caps.supports_64bit_rates,
        caps.maximum_rate,
        caps.scheduler_type
    );

    let upload_rate = match scheduler::validate_rate(args.upload_rate) {
        Ok(v) => v,
        Err(e) => {
            logf!("ERROR: Invalid upload rate: {}", e);
            return 1;
        }
    };
    let download_rate = match scheduler::validate_rate(args.download_rate) {
        Ok(v) => v,
        Err(e) => {
            logf!("ERROR: Invalid download rate: {}", e);
            return 1;
        }
    };

    logf!("Using manually selected scheduler type: {}", args.scheduler);
    logf!(
        "Configuration: interface={}, peer={}, upload-rate={}, download-rate={}, protocol={}, remove={}",
        args.iface, args.peer_key, upload_rate, download_rate, args.protocol, args.remove
    );

    if args.iface.is_empty()
        || args.peer_key.is_empty()
        || args.protocol.is_empty()
        || args.allowed_ips_raw.is_empty()
    {
        logf!("ERROR: interface, peer, protocol, and allowed-ips flags are required");
        return 1;
    }

    if let Err(e) = validators::validate_protocol(&args.protocol) {
        logf!("ERROR: {}", e);
        return 1;
    }

    if which(TC_PATH).is_none() {
        logf!(
            "ERROR: tc command not found at {}. Please install iproute2.",
            TC_PATH
        );
        return 1;
    }

    let ips = match validators::parse_allowed_ips(&args.allowed_ips_raw) {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => {
            logf!("ERROR: -allowed-ips produced no valid entries");
            return 1;
        }
        Err(e) => {
            logf!("ERROR: {}", e);
            return 1;
        }
    };
    let raw_list: Vec<String> = ips.iter().map(|ip| ip.to_string()).collect();
    logf!("Using provided allowed IPs: [{}]", raw_list.join(" "));
    let allowed_ip = &ips[0];

    // args.iface is guaranteed non-empty by the required-flags check above, so
    // iface_validated is Some here. Handle None defensively rather than panic:
    // this is a privileged binary built with panic="abort", and a future
    // refactor of the guards above must not be able to turn a logic slip into
    // an aborting crash.
    let iface = match iface_validated.as_ref() {
        Some(v) => v,
        None => {
            logf!("ERROR: interface flag is required");
            return 1;
        }
    };

    if args.remove {
        return peer_ops::remove_peer_shaping(iface, &args.peer_key, allowed_ip);
    }

    peer_ops::apply_peer_shaping(peer_ops::PeerShapingParams {
        iface,
        peer_key: &args.peer_key,
        upload_rate,
        download_rate,
        upload_rate_original: args.upload_rate_original,
        download_rate_original: args.download_rate_original,
        allowed_ip,
        debug_dump: true,
    })
}

fn read_stdin_json() -> String {
    use std::io::{self, Read};
    let mut buf = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut buf) {
        logf!("ERROR: failed to read batch JSON from stdin: {}", e);
        return String::new();
    }
    buf
}

fn cleanup_on_error(dev: &str) {
    if dev.is_empty() {
        return;
    }
    logf!("WARN: Performing emergency cleanup...");
    let _ = Command::new(TC_PATH)
        .args(["filter", "del", "dev", dev, "parent", "1:"])
        .status();
    let _ = Command::new(TC_PATH)
        .args(["qdisc", "del", "dev", dev, "root"])
        .status();
    let ifb_name = ifb_dev(dev);
    let _ = Command::new(TC_PATH)
        .args(["qdisc", "del", "dev", ifb_name.as_str(), "root"])
        .status();
}

/// Lightweight PATH-search: mirrors `exec.LookPath`.
fn which(path: &str) -> Option<String> {
    if std::path::Path::new(path).is_file() {
        return Some(path.to_string());
    }
    if let Ok(dirs) = std::env::var("PATH") {
        for dir in dirs.split(':') {
            let candidate = std::path::Path::new(dir).join(path);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

// Reference to keep `FilterInfo` reachable via the bin crate even when only
// integration tests use it directly.
#[allow(dead_code)]
fn _touch_filter_info(_: FilterInfo) {}

fn main() -> ExitCode {
    ExitCode::from(run() as u8)
}
