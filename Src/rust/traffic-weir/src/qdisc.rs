// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Root qdisc lifecycle management - port of Src/traffic_weir/qdisc/qdisc.go.

use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::config::{ifb_dev, scheduler_type, set_scheduler_type, SCHEDULER_HFSC, TC_PATH};
use crate::logf;
use crate::validators::{AllowedIp, InterfaceName};

static INTERFACE_MUTEX: Mutex<()> = Mutex::new(());

const MAX_RATE: &str = "10gbit";

pub fn check_ipv6_support(dev: &InterfaceName) -> bool {
    let (_, output) = tc_capture(&["filter", "show", "dev", dev.as_str(), "parent", "1:"]);
    output.contains("protocol ipv6")
}

/// Port of `NeedsIPv6Support` -- delegates to AllowedIp typing.
pub fn needs_ipv6_support(ip: &AllowedIp) -> bool {
    ip.is_v6()
}

pub fn ensure_ipv6_support(dev: &InterfaceName) -> Result<(), String> {
    if check_ipv6_support(dev) {
        logf!("IPv6 support already exists on {}", dev);
        return Ok(());
    }
    logf!(
        "Adding IPv6 base filter at priority 2 to enable IPv6 support on {}...",
        dev
    );
    let args = [
        "filter",
        "add",
        "dev",
        dev.as_str(),
        "protocol",
        "ipv6",
        "parent",
        "1:",
        "prio",
        "2",
        "u32",
        "match",
        "ip6",
        "src",
        "::/0",
        "flowid",
        "1:99",
    ];
    let (ok, output) = tc_capture(&args);
    if !ok {
        return Err(format!("failed to add IPv6 base filter: output: {output}"));
    }
    logf!("Successfully added IPv6 support to {}", dev);
    Ok(())
}

/// Port of `AddDualStackSupport`.
pub fn add_dual_stack_support(dev: &InterfaceName) -> Result<(), String> {
    let ipv4 = [
        "filter",
        "add",
        "dev",
        dev.as_str(),
        "protocol",
        "ip",
        "parent",
        "1:",
        "prio",
        "100",
        "u32",
        "match",
        "u32",
        "0",
        "0",
        "flowid",
        "1:99",
    ];
    if let (false, output) = tc_capture(&ipv4) {
        logf!(
            "WARNING: Could not add IPv4 base filter: output: {}",
            output
        );
    }
    let ipv6 = [
        "filter",
        "add",
        "dev",
        dev.as_str(),
        "protocol",
        "ipv6",
        "parent",
        "1:",
        "prio",
        "101",
        "u32",
        "match",
        "ip6",
        "src",
        "::/0",
        "flowid",
        "1:99",
    ];
    if let (false, output) = tc_capture(&ipv6) {
        logf!(
            "WARNING: Could not add IPv6 base filter at priority 101: output: {}",
            output
        );
    }
    logf!("Successfully added dual-stack support to qdisc on {}", dev);
    Ok(())
}

pub fn check_and_setup_root_qdisc(dev: &InterfaceName) -> Result<(), String> {
    check_and_setup_root_qdisc_with_ipv6(dev, None)
}

/// Port of `CheckAndSetupRootQdiscWithIPv6`. `ip` is only used for the
/// preserve/swap decision when the qdisc on the wire is a different scheduler
/// kind than the one requested; matching Go's behaviour we don't need it for
/// any branch other than logging.
pub fn check_and_setup_root_qdisc_with_ipv6(
    dev: &InterfaceName,
    _ip: Option<&AllowedIp>,
) -> Result<(), String> {
    let _guard = INTERFACE_MUTEX.lock().map_err(|e| e.to_string())?;
    logf!("Acquired lock for interface {}", dev);

    let (ok, output) = tc_capture(&["qdisc", "show", "dev", dev.as_str()]);
    if !ok {
        return Err(format!("failed to check qdisc on {dev}: {output}"));
    }

    let desired = scheduler_type();
    if output.contains(&format!("qdisc {desired}")) {
        logf!(
            "Desired {} qdisc already exists on {}, preserving existing setup",
            desired,
            dev
        );
        return Ok(());
    }

    // Scan for any other (non-noqueue) root qdisc.
    let mut existing_kind = String::new();
    for line in output.lines() {
        if line.contains("qdisc") && line.contains("root") && !line.contains("qdisc noqueue") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && parts[0] == "qdisc" {
                existing_kind = parts[1].to_string();
                break;
            }
        }
    }

    if !existing_kind.is_empty() && existing_kind != desired {
        let (ok_classes, class_output) = tc_capture(&["class", "show", "dev", dev.as_str()]);
        let mut has_active_classes = false;
        if ok_classes {
            for line in class_output.lines() {
                if line.contains("class ") && !line.contains("1:99") && !line.contains("root") {
                    has_active_classes = true;
                    break;
                }
            }
        }

        if has_active_classes {
            logf!(
                "WARNING: Interface {} has {} qdisc but -scheduler {} was specified",
                dev,
                existing_kind,
                desired
            );
            logf!(
                "INFO: Preserving existing {} qdisc (has active peer rate limits)",
                existing_kind
            );
            logf!("TIP: Remove all peer rate limits first or use --nuke to switch scheduler types");
            set_scheduler_type(&existing_kind);
            logf!(
                "Using existing {} qdisc for rate limiting operations",
                scheduler_type()
            );
            return Ok(());
        } else {
            logf!(
                "INFO: Found existing {} qdisc on {} with no active classes",
                existing_kind,
                dev
            );
            logf!("INFO: Swapping to {} qdisc as requested", desired);
            let (_, del_output) = tc_capture(&["qdisc", "del", "dev", dev.as_str(), "root"]);
            if !del_output.is_empty() {
                logf!(
                    "WARNING: Could not remove existing qdisc: output: {}",
                    del_output
                );
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    logf!("Setting up {} qdisc on {}...", scheduler_type(), dev);

    match setup_root_qdisc(dev) {
        Ok(()) => Ok(()),
        Err(e) if e.contains("Exclusivity flag on") || e.contains("File exists") => {
            logf!("Exclusivity flag detected, attempting forced cleanup and retry...");
            let _ = tc_capture(&["qdisc", "del", "dev", dev.as_str(), "root"]);
            let _ = tc_capture(&["qdisc", "del", "dev", dev.as_str(), "ingress"]);
            thread::sleep(Duration::from_millis(500));
            setup_root_qdisc(dev).map_err(|e2| format!("failed to set up qdisc on {dev}: {e2}"))
        }
        Err(e) => Err(format!("failed to set up qdisc on {dev}: {e}")),
    }
}

pub fn setup_root_qdisc(dev: &InterfaceName) -> Result<(), String> {
    let kind = scheduler_type();
    let qdisc_args: Vec<&str> = if kind == SCHEDULER_HFSC {
        logf!("Setting up root HFSC qdisc on {}...", dev);
        vec![
            "qdisc",
            "add",
            "dev",
            dev.as_str(),
            "root",
            "handle",
            "1:",
            "hfsc",
            "default",
            "99",
        ]
    } else {
        logf!("Setting up root HTB qdisc on {}...", dev);
        vec![
            "qdisc",
            "add",
            "dev",
            dev.as_str(),
            "root",
            "handle",
            "1:",
            "htb",
            "default",
            "99",
            "direct_qlen",
            "1000",
        ]
    };
    let (ok, output) = tc_capture(&qdisc_args);
    if !ok {
        return Err(format!(
            "failed to set up root qdisc on {dev}: Output: {output}"
        ));
    }

    if kind == SCHEDULER_HFSC {
        let args = [
            "class",
            "add",
            "dev",
            dev.as_str(),
            "parent",
            "1:",
            "classid",
            "1:1",
            "hfsc",
            "ls",
            "rate",
            MAX_RATE,
            "ul",
            "rate",
            MAX_RATE,
        ];
        match tc_capture(&args) {
            (true, _) => logf!("Created root class 1:1 on {} with rate {}", dev, MAX_RATE),
            (false, out) => logf!("WARNING: Could not create root class 1:1: output: {}", out),
        }
        let args = [
            "class",
            "add",
            "dev",
            dev.as_str(),
            "parent",
            "1:1",
            "classid",
            "1:99",
            "hfsc",
            "ls",
            "rate",
            MAX_RATE,
            "ul",
            "rate",
            MAX_RATE,
        ];
        match tc_capture(&args) {
            (true, _) => logf!("Created default class 1:99 on {}", dev),
            (false, out) => logf!(
                "WARNING: Could not create default class 1:99: output: {}",
                out
            ),
        }
    } else {
        let args = [
            "class",
            "add",
            "dev",
            dev.as_str(),
            "parent",
            "1:",
            "classid",
            "1:1",
            "htb",
            "rate",
            MAX_RATE,
            "ceil",
            MAX_RATE,
        ];
        match tc_capture(&args) {
            (true, _) => logf!("Created root class 1:1 on {} with rate {}", dev, MAX_RATE),
            (false, out) => logf!("WARNING: Could not create root class 1:1: output: {}", out),
        }
        let args = [
            "class",
            "add",
            "dev",
            dev.as_str(),
            "parent",
            "1:1",
            "classid",
            "1:99",
            "htb",
            "rate",
            MAX_RATE,
            "ceil",
            MAX_RATE,
        ];
        match tc_capture(&args) {
            (true, _) => logf!("Created default class 1:99 on {}", dev),
            (false, out) => logf!(
                "WARNING: Could not create default class 1:99: output: {}",
                out
            ),
        }
    }

    if let Err(e) = add_dual_stack_support(dev) {
        logf!("WARNING: Could not add dual-stack support: {}", e);
    }
    logf!("Successfully set up root qdisc on {}", dev);
    Ok(())
}

/// Port of `NukeInterface`.
pub fn nuke_interface(dev: &InterfaceName) -> Result<(), String> {
    let _guard = INTERFACE_MUTEX.lock().map_err(|e| e.to_string())?;
    logf!("Acquired lock for nuking interface {}", dev);
    logf!("Nuking all traffic control on interface {}...", dev);

    let ifb = ifb_dev(dev.as_str());

    match tc_capture(&["qdisc", "del", "dev", dev.as_str(), "ingress"]) {
        (true, _) => logf!("Successfully removed ingress qdisc from {}", dev),
        (false, out) => logf!(
            "NOTE: Removing ingress qdisc returned: Output: {} (may not exist)",
            out
        ),
    }
    match tc_capture(&["qdisc", "del", "dev", dev.as_str(), "root"]) {
        (true, _) => logf!("Successfully removed root qdisc from {}", dev),
        (false, out) => logf!(
            "NOTE: Removing root qdisc returned: Output: {} (may not exist)",
            out
        ),
    }
    match tc_capture(&["qdisc", "del", "dev", ifb.as_str(), "root"]) {
        (true, _) => logf!("Successfully removed root qdisc from IFB device {}", ifb),
        (false, out) => logf!(
            "NOTE: Removing IFB qdisc returned: Output: {} (may not exist)",
            out
        ),
    }
    let (ok, out) = run_combined("ip", &["link", "del", ifb.as_str()]);
    if ok {
        logf!("Successfully removed IFB device {}", ifb);
    } else {
        logf!(
            "NOTE: Removing IFB device returned: Output: {} (may not exist)",
            out
        );
    }
    Ok(())
}

// --- helpers ---

fn tc_capture(args: &[&str]) -> (bool, String) {
    run_combined(TC_PATH, args)
}

fn run_combined(prog: &str, args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new(prog);
    cmd.args(args);
    match cmd.output() {
        Ok(out) => {
            let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
            combined.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.success(), combined)
        }
        Err(e) => (false, e.to_string()),
    }
}
