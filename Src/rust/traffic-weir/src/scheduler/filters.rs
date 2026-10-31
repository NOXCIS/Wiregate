// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// tc filter manipulation and `tc filter show` output parsing.
//
// Mirrors Src/traffic_weir/scheduler/filters.go: same order of fallback
// attempts (flower first, u32 as fallback), same priority numbers, same
// default filter priority 9999 for the catch-all to class 1:99.

use std::process::Command;
use std::time::Duration;

use crate::config::{scheduler_type, TC_PATH};
use crate::logf;
use crate::validators::AllowedIp;

/// Parsed filter descriptor from `tc filter show` output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterInfo {
    pub handle: String,
    pub kind: String, // "flower" or "u32"
    pub priority: String,
}

/// Port of `ParseFilterOutput` in Go (returns just handles).
pub fn parse_filter_output(output: &str, target_ip: &str) -> Vec<String> {
    parse_filter_output_with_info(output, target_ip)
        .into_iter()
        .map(|f| f.handle)
        .collect()
}

/// Port of `ParseFilterOutputWithInfo` in Go (returns full filter metadata).
pub fn parse_filter_output_with_info(output: &str, target_ip: &str) -> Vec<FilterInfo> {
    let mut out: Vec<FilterInfo> = Vec::new();
    let mut current = FilterInfo::default();
    let mut in_block = false;

    for line in output.split('\n') {
        if line.starts_with("filter") {
            current = FilterInfo::default();
            in_block = true;
            let parts: Vec<&str> = line.split_whitespace().collect();
            for (i, part) in parts.iter().enumerate() {
                if (*part == "pref" || *part == "prio") && i + 1 < parts.len() {
                    current.priority = parts[i + 1].to_string();
                }
                if *part == "flower" {
                    current.kind = "flower".to_string();
                }
                if *part == "u32" {
                    current.kind = "u32".to_string();
                }
                if *part == "handle" && i + 1 < parts.len() {
                    current.handle = parts[i + 1].to_string();
                }
                if *part == "fh" && i + 1 < parts.len() {
                    current.handle = parts[i + 1].to_string();
                }
            }

            if line.contains(target_ip) && !current.handle.is_empty() {
                out.push(current.clone());
                in_block = false;
                continue;
            }
        }

        if in_block && !current.handle.is_empty() {
            let hits = line.contains(&format!("match {target_ip}"))
                || line.contains(&format!("src {target_ip}"))
                || line.contains(&format!("src_ip {target_ip}"))
                || line.contains(&format!("dst {target_ip}"))
                || line.contains(&format!("dst_ip {target_ip}"));
            if hits {
                out.push(current.clone());
                in_block = false;
            }
        }
    }
    out
}

/// Parent L3 parameters derived from an IP: (protocol, match_type, priority, cidr).
fn proto_bits(ip: &AllowedIp) -> (&'static str, &'static str, &'static str, String) {
    if ip.is_v6() {
        ("ipv6", "ip6", "2", ip.host_cidr())
    } else {
        ("ip", "ip", "1", ip.host_cidr())
    }
}

/// Add u32/flower filters for an IP on `dev`. When `upload_rate > 0`, the
/// filter matches source IP; when `download_rate > 0`, destination IP.
///
/// Mirrors `TryAddFiltersForIP` in Src/traffic_weir/scheduler/filters.go
/// including the flower-first, u32-fallback chain and retry budget.
pub fn try_add_filters_for_ip(
    dev: &str,
    class_id: &str,
    ip: &AllowedIp,
    upload_rate: i64,
    download_rate: i64,
) -> Result<(), String> {
    logf!(
        "Adding filters on device {} for peer {} (upload: {}, download: {})",
        dev,
        ip,
        upload_rate,
        download_rate
    );
    let _timeout = Duration::from_secs(10); // kept for parity with Go's ctx

    let (protocol, match_type, priority, ip_with_mask) = proto_bits(ip);

    if upload_rate > 0 {
        logf!(
            "Adding upload filter for {} on {} (flowid {})",
            ip_with_mask,
            dev,
            class_id
        );
        let flower = [
            "filter",
            "add",
            "dev",
            dev,
            "protocol",
            protocol,
            "parent",
            "1:",
            "prio",
            priority,
            "flower",
            "src_ip",
            &ip_with_mask,
            "classid",
            class_id,
        ];
        if !run_ok(&flower) {
            let u32_cmd = [
                "filter",
                "add",
                "dev",
                dev,
                "protocol",
                protocol,
                "parent",
                "1:",
                "prio",
                priority,
                "u32",
                "match",
                match_type,
                "src",
                &ip_with_mask,
                "flowid",
                class_id,
            ];
            let (ok, output) = run_capture(&u32_cmd);
            if !ok {
                return Err(format!("failed to add upload filter on {dev}: {output}"));
            }
        }
        logf!(
            "Successfully added upload filter for {} on {}",
            ip_with_mask,
            dev
        );
    }

    if download_rate > 0 {
        logf!(
            "Adding download filter for {} on {} (flowid {})",
            ip_with_mask,
            dev,
            class_id
        );
        let flower = [
            "filter",
            "add",
            "dev",
            dev,
            "protocol",
            protocol,
            "parent",
            "1:",
            "prio",
            priority,
            "flower",
            "dst_ip",
            &ip_with_mask,
            "classid",
            class_id,
        ];
        if !run_ok(&flower) {
            let u32_cmd = [
                "filter",
                "add",
                "dev",
                dev,
                "protocol",
                protocol,
                "parent",
                "1:",
                "prio",
                priority,
                "u32",
                "match",
                match_type,
                "dst",
                &ip_with_mask,
                "flowid",
                class_id,
            ];
            let (ok, output) = run_capture(&u32_cmd);
            if !ok {
                return Err(format!("failed to add download filter on {dev}: {output}"));
            }
        }
        logf!(
            "Successfully added download filter for {} on {}",
            ip_with_mask,
            dev
        );
    }

    if ip.is_v6() {
        if let Err(e) = setup_ipv6_filters(dev, class_id, ip) {
            return Err(format!("failed to set up IPv6 filters on {dev}: {e}"));
        }
    }
    logf!(
        "Successfully added all filters for peer {} on device {}",
        ip,
        dev
    );
    Ok(())
}

/// Port of `SetupIPv6Filters`: adds an additional u32 IPv6 src match as a
/// belt-and-braces fallback on IPv6 peers.
pub fn setup_ipv6_filters(dev: &str, class_id: &str, ip: &AllowedIp) -> Result<(), String> {
    if !ip.is_v6() {
        return Ok(());
    }
    let ip_only = ip.ip_only();
    let args = [
        "filter", "add", "dev", dev, "protocol", "ipv6", "parent", "1:", "prio", "2", "u32",
        "match", "ip6", "src", &ip_only, "flowid", class_id,
    ];
    let (ok, output) = run_capture(&args);
    if !ok {
        return Err(format!("failed to add IPv6 filter on {dev}: {output}"));
    }
    Ok(())
}

/// Port of `AddPassthroughFilter`: routes this peer's download traffic to
/// class 1:99 so ACKs have a fast path when only upload is limited.
pub fn add_passthrough_filter(dev: &str, ip: &AllowedIp) -> Result<(), String> {
    let (protocol, match_type, priority, ip_with_mask) = proto_bits(ip);
    logf!(
        "Adding passthrough download filter for {} on {} (flowid 1:99)",
        ip_with_mask,
        dev
    );
    let flower = [
        "filter",
        "add",
        "dev",
        dev,
        "protocol",
        protocol,
        "parent",
        "1:",
        "prio",
        priority,
        "flower",
        "dst_ip",
        &ip_with_mask,
        "classid",
        "1:99",
    ];
    if !run_ok(&flower) {
        let u32_cmd = [
            "filter",
            "add",
            "dev",
            dev,
            "protocol",
            protocol,
            "parent",
            "1:",
            "prio",
            priority,
            "u32",
            "match",
            match_type,
            "dst",
            &ip_with_mask,
            "flowid",
            "1:99",
        ];
        let (ok, output) = run_capture(&u32_cmd);
        if !ok {
            return Err(format!(
                "failed to add passthrough filter on {dev}: {output}"
            ));
        }
    }
    logf!(
        "Successfully added passthrough download filter for {} on {}",
        ip_with_mask,
        dev
    );
    Ok(())
}

/// Port of `AddDefaultFilterOnDevice`: installs both directions as a catch-all
/// at priority 9999 pointing at the unlimited class 1:99.
pub fn add_default_filter_on_device(dev: &str, ip: &AllowedIp) -> Result<(), String> {
    let (protocol, match_type, _, _) = proto_bits(ip);
    let ip_only = ip.ip_only();

    let upload = [
        "filter", "add", "dev", dev, "parent", "1:", "protocol", protocol, "prio", "9999", "u32",
        "match", match_type, "src", &ip_only, "flowid", "1:99",
    ];
    let (ok, output) = run_capture(&upload);
    if !ok {
        return Err(format!(
            "failed to add default upload filter on {dev}: {output}"
        ));
    }

    let download = [
        "filter", "add", "dev", dev, "parent", "1:", "protocol", protocol, "prio", "9999", "u32",
        "match", match_type, "dst", &ip_only, "flowid", "1:99",
    ];
    let (ok, output) = run_capture(&download);
    if !ok {
        return Err(format!(
            "failed to add default download filter on {dev}: {output}"
        ));
    }
    Ok(())
}

/// Port of `RemoveFilter`: enumerates current filters, deletes those that
/// match our IP by handle (flower-aware), then issues a best-effort generic
/// flower+u32 delete as a fallback. Also recurses into the corresponding IFB
/// device if called on a non-ifb interface.
pub fn remove_filter(dev: &str, ip: &AllowedIp) -> Result<(), String> {
    let (protocol, match_type, _, ip_with_mask) = proto_bits(ip);
    let ip_only = ip.ip_only();

    let list = tc_cmd(&["filter", "show", "dev", dev, "parent", "1:"]);
    let (_, output) = capture(list);
    let filters = parse_filter_output_with_info(&output, &ip_only);
    logf!(
        "Found {} filters to remove on {} for IP {}",
        filters.len(),
        dev,
        ip_only
    );

    for f in &filters {
        let prio = if f.priority.is_empty() {
            "1"
        } else {
            f.priority.as_str()
        };
        let args: Vec<&str> = if f.kind == "flower" {
            vec![
                "filter",
                "del",
                "dev",
                dev,
                "parent",
                "1:",
                "handle",
                f.handle.as_str(),
                "prio",
                prio,
                "protocol",
                protocol,
                "flower",
            ]
        } else {
            vec![
                "filter",
                "del",
                "dev",
                dev,
                "parent",
                "1:",
                "handle",
                f.handle.as_str(),
                "prio",
                prio,
                "protocol",
                protocol,
                "u32",
            ]
        };
        let (ok, output) = run_capture(&args);
        if !ok {
            logf!(
                "NOTE: Filter removal (handle {}, type {}) on {} returned: {} (usually safe to ignore)",
                f.handle, f.kind, dev, output
            );
        } else {
            logf!(
                "Successfully removed {} filter handle {} on {}",
                f.kind,
                f.handle,
                dev
            );
        }
    }

    let _ = run_capture(&[
        "filter", "del", "dev", dev, "parent", "1:", "protocol", protocol, "prio", "1", "flower",
    ]);
    let _ = run_capture(&[
        "filter",
        "del",
        "dev",
        dev,
        "parent",
        "1:",
        "protocol",
        protocol,
        "prio",
        "1",
        "u32",
        "match",
        match_type,
        "dst",
        &ip_with_mask,
    ]);

    if !dev.starts_with("ifb-") {
        let ifb_name = crate::config::ifb_dev(dev);
        let _ = remove_filter(&ifb_name, ip);
    }
    Ok(())
}

// ---- small process helpers local to this module ------------------------

fn tc_cmd(args: &[&str]) -> Command {
    let mut c = Command::new(TC_PATH);
    c.args(args);
    c
}

fn run_ok(args: &[&str]) -> bool {
    let (ok, _) = run_capture(args);
    ok
}

fn run_capture(args: &[&str]) -> (bool, String) {
    capture(tc_cmd(args))
}

fn capture(mut cmd: Command) -> (bool, String) {
    match cmd.output() {
        Ok(out) => {
            let mut merged = String::from_utf8_lossy(&out.stdout).into_owned();
            merged.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.success(), merged)
        }
        Err(e) => (false, e.to_string()),
    }
}

// Reference to suppress unused warning while scheduler_type() reads are
// intentionally absent from this module (they are used by class creation).
#[allow(dead_code)]
fn _touch_scheduler_type() -> String {
    scheduler_type()
}
