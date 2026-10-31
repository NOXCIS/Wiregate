// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// IFB (Intermediate Functional Block) device management.
//
// Port of Src/traffic_weir/ifb/ifb.go. Preserves the exact unique error
// string `"IFB is not supported on this system"` since main.rs compares by
// byte-equality to decide whether to fall back to SetupBasicTCShaping.

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::config::{ifb_dev, TC_PATH};
use crate::logf;
use crate::validators::{AllowedIp, InterfaceName};

pub const IFB_NOT_SUPPORTED: &str = "IFB is not supported on this system";

pub fn check_ifb_support() -> bool {
    if Path::new("/sys/module/ifb").exists() {
        return true;
    }
    if let Ok(status) = Command::new("modprobe").arg("ifb").status() {
        if status.success() {
            return true;
        }
    }
    let ok = Command::new("ip")
        .args(["link", "add", "test_ifb", "type", "ifb"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        let _ = Command::new("ip")
            .args(["link", "del", "test_ifb"])
            .status();
        return true;
    }
    false
}

pub fn setup_ifb(real_dev: &InterfaceName) -> Result<(), String> {
    let ifb = ifb_dev(real_dev.as_str());
    logf!("Setting up IFB device {} for interface {}", ifb, real_dev);

    if !check_ifb_support() {
        return Err(IFB_NOT_SUPPORTED.to_string());
    }

    let (exists, _) = run_capture("ip", &["link", "show", ifb.as_str()]);
    if !exists {
        logf!("IFB device {} does not exist, creating...", ifb);
        let (ok, output) = run_capture("ip", &["link", "add", ifb.as_str(), "type", "ifb"]);
        if !ok {
            logf!("ERROR: Failed to create IFB device: Output: {}", output);
            return Err(format!(
                "failed to create IFB device {ifb}: output: {output}"
            ));
        }
    }

    let (_, txq_out) = run_capture(
        "ip",
        &["link", "set", "dev", ifb.as_str(), "txqueuelen", "1000"],
    );
    if !txq_out.is_empty() {
        logf!(
            "WARNING: Failed to set txqueuelen on IFB device: Output: {}",
            txq_out
        );
    }

    let (ok, output) = run_capture("ip", &["link", "set", "dev", ifb.as_str(), "up"]);
    if !ok {
        logf!("ERROR: Failed to bring up IFB device: Output: {}", output);
        return Err(format!(
            "failed to set IFB device {ifb} up: output: {output}"
        ));
    }

    let (ok_q, show_output) = run_capture(
        TC_PATH,
        &["qdisc", "show", "dev", real_dev.as_str(), "ingress"],
    );
    let ingress_exists = ok_q && show_output.contains("ingress");

    if !ingress_exists {
        logf!("Adding ingress qdisc to {}", real_dev);
        let (ok, output) = run_capture(
            TC_PATH,
            &[
                "qdisc",
                "add",
                "dev",
                real_dev.as_str(),
                "handle",
                "ffff:",
                "ingress",
            ],
        );
        if !ok {
            logf!("ERROR: Failed to add ingress qdisc: Output: {}", output);
            return Err(format!("failed to add ingress qdisc on {real_dev}"));
        }
        thread::sleep(Duration::from_millis(100));
        let (_, verify) = run_capture(
            TC_PATH,
            &["qdisc", "show", "dev", real_dev.as_str(), "ingress"],
        );
        if !verify.contains("ingress") {
            return Err(format!(
                "failed to verify ingress qdisc creation on {real_dev}"
            ));
        }
    }

    let ifb_iface = InterfaceName::try_from(ifb.as_str())?;
    crate::qdisc::check_and_setup_root_qdisc(&ifb_iface)
}

/// Port of `AddIngressRedirect`. `ifb` is the IFB device name computed by the
/// caller.
pub fn add_ingress_redirect(
    real_dev: &InterfaceName,
    allowed_ip: &AllowedIp,
    ifb: &str,
) -> Result<(), String> {
    logf!(
        "Adding ingress redirect from {} to {} for IP {}",
        real_dev,
        ifb,
        allowed_ip
    );

    let (_, show_output) = run_capture(
        TC_PATH,
        &["qdisc", "show", "dev", real_dev.as_str(), "ingress"],
    );
    if !show_output.contains("ingress") {
        logf!("ERROR: Ingress qdisc not found on {}", real_dev);
        return Err(format!("ingress qdisc not found on {real_dev}"));
    }

    let ip_only = allowed_ip.ip_only();
    let (protocol, match_type, ip_with_mask) = if allowed_ip.is_v6() {
        ("ipv6", "ip6", format!("{ip_only}/128"))
    } else {
        ("ip", "ip", format!("{ip_only}/32"))
    };

    // Remove any existing redirect filters for this IP.
    let (_, output) = run_capture(
        TC_PATH,
        &[
            "filter",
            "show",
            "dev",
            real_dev.as_str(),
            "parent",
            "ffff:",
        ],
    );
    let handles = parse_ingress_filter_output(&output, &ip_only);
    for handle in &handles {
        let (ok, out) = run_capture(
            TC_PATH,
            &[
                "filter",
                "del",
                "dev",
                real_dev.as_str(),
                "parent",
                "ffff:",
                "handle",
                handle,
                "prio",
                "1",
            ],
        );
        if !ok {
            logf!(
                "NOTE: Filter removal (handle {}) returned: Output: {}",
                handle,
                out
            );
        }
    }

    // Add new redirect filter with retries.
    for attempt in 0..3 {
        let args = [
            "filter",
            "add",
            "dev",
            real_dev.as_str(),
            "parent",
            "ffff:",
            "protocol",
            protocol,
            "prio",
            "1",
            "u32",
            "match",
            match_type,
            "src",
            ip_with_mask.as_str(),
            "action",
            "mirred",
            "egress",
            "redirect",
            "dev",
            ifb,
        ];
        let (ok, output) = run_capture(TC_PATH, &args);
        if ok {
            logf!("Successfully added ingress redirect");
            return Ok(());
        }
        if attempt == 2 {
            return Err(format!(
                "failed to add ingress redirect filter after retries: output: {output}"
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Port of `SetupBasicTCShaping` (ingress + police filter fallback when IFB
/// isn't available).
pub fn setup_basic_tc_shaping(
    dev: &InterfaceName,
    allowed_ip: &AllowedIp,
    rate_kbps: i64,
) -> Result<(), String> {
    logf!(
        "Setting up basic tc shaping on {} for IP {} at {} Kbps",
        dev,
        allowed_ip,
        rate_kbps
    );

    let (_, output) = run_capture(TC_PATH, &["qdisc", "add", "dev", dev.as_str(), "ingress"]);
    if !output.is_empty() {
        logf!(
            "NOTE: Adding ingress qdisc returned: Output: {} (may already exist)",
            output
        );
    }

    let rate_bits = rate_kbps * 1000;
    let burst = rate_kbps * 125;

    let ip_only = allowed_ip.ip_only();
    let (protocol, match_type, ip_with_mask) = if allowed_ip.is_v6() {
        ("ipv6", "ip6", format!("{ip_only}/128"))
    } else {
        ("ip", "ip", format!("{ip_only}/32"))
    };

    let rate_arg = format!("{rate_bits}bit");
    let burst_arg = format!("{burst}");
    let args = [
        "filter",
        "add",
        "dev",
        dev.as_str(),
        "parent",
        "ffff:",
        "protocol",
        protocol,
        "prio",
        "1",
        "u32",
        "match",
        match_type,
        "src",
        ip_with_mask.as_str(),
        "police",
        "rate",
        rate_arg.as_str(),
        "burst",
        burst_arg.as_str(),
        "drop",
        "flowid",
        ":1",
    ];
    let (ok, output) = run_capture(TC_PATH, &args);
    if !ok {
        return Err(format!("failed to add policing filter: output: {output}"));
    }
    Ok(())
}

/// Port of the private `parseFilterOutput` in ifb.go (narrower than the
/// scheduler::filters version: no flower-awareness, ingress-only).
pub fn parse_ingress_filter_output(output: &str, target_ip: &str) -> Vec<String> {
    let mut handles = Vec::new();
    let mut current = String::new();
    for line in output.split('\n') {
        if line.starts_with("filter") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            for (i, p) in parts.iter().enumerate() {
                if *p == "handle" && i + 1 < parts.len() {
                    current = parts[i + 1].to_string();
                    break;
                }
            }
        }
        if !current.is_empty()
            && (line.contains(&format!("match {target_ip}"))
                || line.contains(&format!("src {target_ip}"))
                || line.contains(&format!("dst {target_ip}")))
        {
            handles.push(std::mem::take(&mut current));
        }
    }
    handles
}

fn run_capture(prog: &str, args: &[&str]) -> (bool, String) {
    let mut c = Command::new(prog);
    c.args(args);
    match c.output() {
        Ok(out) => {
            let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
            combined.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.success(), combined)
        }
        Err(e) => (false, e.to_string()),
    }
}
