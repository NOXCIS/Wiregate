// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Per-peer tc shaping — shared by single-peer CLI and -batch stdin mode.

use std::process::Command;

use crate::config::{ifb_dev, set_scheduler_type};
use crate::ifb;
use crate::logf;
use crate::qdisc;
use crate::scheduler::{
    add_default_filter_on_device, add_passthrough_filter, create_class, init_64bit_support,
    peer_to_class_base, remove_filter, remove_peer_rate_limit_on_device, try_add_filters_for_ip,
    validate_rate,
};
use crate::validators::{AllowedIp, InterfaceName, PeerId};

/// Parameters for per-peer download/upload shaping.
pub struct PeerShapingParams<'a> {
    pub iface: &'a InterfaceName,
    pub peer_key: &'a str,
    pub upload_rate: i64,
    pub download_rate: i64,
    pub upload_rate_original: i64,
    pub download_rate_original: i64,
    pub allowed_ip: &'a AllowedIp,
    pub debug_dump: bool,
}

/// Apply download/upload shaping for one peer. Returns 0 on success, 1 on failure.
pub fn apply_peer_shaping(params: PeerShapingParams<'_>) -> i32 {
    let PeerShapingParams {
        iface,
        peer_key,
        upload_rate,
        download_rate,
        upload_rate_original,
        download_rate_original,
        allowed_ip,
        debug_dump,
    } = params;
    logf!("Checking existing traffic control setup on main interface...");
    if let Err(e) = qdisc::check_and_setup_root_qdisc_with_ipv6(iface, Some(allowed_ip)) {
        logf!("ERROR: Failed to set up root qdisc: {}", e);
        return 1;
    }

    if qdisc::needs_ipv6_support(allowed_ip) {
        if let Err(e) = qdisc::ensure_ipv6_support(iface) {
            logf!("WARNING: Could not ensure IPv6 support: {}", e);
        }
    }

    let class_base = peer_to_class_base(peer_key);
    let download_class_id = format!("1:{class_base}2");
    let upload_class_id = format!("1:{class_base}1");

    if download_rate_original > 0 {
        logf!("Setting up download rate limit: {} Kbps", download_rate);
        if let Err(e) = create_class(iface.as_str(), &download_class_id, download_rate) {
            logf!("ERROR: Error creating download rate limit class: {}", e);
            return 1;
        }
        if let Err(e) = try_add_filters_for_ip(
            iface.as_str(),
            &download_class_id,
            allowed_ip,
            0,
            download_rate,
        ) {
            logf!(
                "ERROR: Error setting up download rate limits for peer {}: {}",
                peer_key,
                e
            );
            return 1;
        }
    } else if download_rate_original == 0 && upload_rate_original > 0 {
        logf!(
            "No download rate limit requested - adding explicit pass-through filter for download/ACKs"
        );
        let _ = remove_filter(iface.as_str(), allowed_ip);
        if let Err(e) = add_passthrough_filter(iface.as_str(), allowed_ip) {
            logf!(
                "WARNING: Could not add passthrough filter for download: {}",
                e
            );
        }
    } else {
        logf!("No download rate limit requested (unlimited)");
        let _ = remove_filter(iface.as_str(), allowed_ip);
    }

    if upload_rate_original > 0 {
        logf!("Setting up upload rate limit: {} Kbps", upload_rate);
        let ifb_name = ifb_dev(iface.as_str());
        match ifb::setup_ifb(iface) {
            Ok(()) => {
                if let Err(e) = ifb::add_ingress_redirect(iface, allowed_ip, ifb_name.as_str()) {
                    logf!("ERROR: Error adding ingress redirect: {}", e);
                    return 1;
                }
                let ifb_iface = match InterfaceName::try_from(ifb_name.as_str()) {
                    Ok(v) => v,
                    Err(e) => {
                        logf!("ERROR: Invalid IFB device name {}: {}", ifb_name, e);
                        return 1;
                    }
                };
                if let Err(e) = qdisc::check_and_setup_root_qdisc(&ifb_iface) {
                    logf!("ERROR: Error setting up root qdisc on IFB device: {}", e);
                    return 1;
                }
                if let Err(e) = create_class(ifb_name.as_str(), &upload_class_id, upload_rate) {
                    logf!("ERROR: Error creating upload class on IFB device: {}", e);
                    return 1;
                }
                if let Err(e) = try_add_filters_for_ip(
                    ifb_name.as_str(),
                    &upload_class_id,
                    allowed_ip,
                    upload_rate,
                    0,
                ) {
                    logf!(
                        "ERROR: Error setting up upload rate limits for peer {} on IFB device: {}",
                        peer_key,
                        e
                    );
                    return 1;
                }
            }
            Err(e) if e == ifb::IFB_NOT_SUPPORTED => {
                logf!("WARNING: IFB not supported, falling back to basic tc shaping");
                if let Err(e) = ifb::setup_basic_tc_shaping(iface, allowed_ip, upload_rate) {
                    logf!("ERROR: Error setting up basic tc shaping: {}", e);
                    return 1;
                }
            }
            Err(e) => {
                logf!("ERROR: Error setting up IFB device: {}", e);
                return 1;
            }
        }
    } else {
        logf!("No upload rate limit requested (unlimited)");
        let ifb_name = ifb_dev(iface.as_str());
        let _ = remove_filter(ifb_name.as_str(), allowed_ip);
    }

    logf!(
        "Successfully configured rate limiting for peer {} on interface {}",
        peer_key,
        iface
    );
    if debug_dump {
        dump_tc_debug(iface.as_str());
    }
    0
}

/// Remove shaping for one peer. Returns 0 on success, 1 on failure.
pub fn remove_peer_shaping(iface: &InterfaceName, peer_key: &str, allowed_ip: &AllowedIp) -> i32 {
    logf!(
        "Resetting (removing) rate limits for peer {} on interface {}...",
        peer_key,
        iface
    );
    if let Err(e) = remove_peer_rate_limit_on_device(iface.as_str(), allowed_ip, peer_key) {
        logf!("ERROR: Error removing rate limits on interface: {}", e);
        return 1;
    }
    let ifb_name = ifb_dev(iface.as_str());
    let ifb_exists = Command::new("ip")
        .args(["link", "show", ifb_name.as_str()])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ifb_exists {
        if let Err(e) = remove_peer_rate_limit_on_device(ifb_name.as_str(), allowed_ip, peer_key) {
            logf!("ERROR: Error removing rate limits on IFB device: {}", e);
            return 1;
        }
        if let Err(e) = add_default_filter_on_device(ifb_name.as_str(), allowed_ip) {
            logf!("ERROR: Error adding default filter on IFB device: {}", e);
            return 1;
        }
    }
    if let Err(e) = add_default_filter_on_device(iface.as_str(), allowed_ip) {
        logf!("ERROR: Error adding default filter on interface: {}", e);
        return 1;
    }
    logf!(
        "Successfully removed rate limits for peer {} on interface {}",
        peer_key,
        iface
    );
    0
}

#[derive(serde::Deserialize)]
struct BatchPeerEntry {
    peer: String,
    #[serde(default)]
    upload_rate: i64,
    #[serde(default)]
    download_rate: i64,
    allowed_ips: String,
    #[serde(default)]
    scheduler: Option<String>,
    /// When true, remove shaping for this peer instead of applying limits.
    #[serde(default)]
    remove: bool,
}

/// Apply shaping for many peers in one process. JSON array on stdin; interface
/// and protocol come from CLI flags. Returns 0 if all peers succeed, 1 if any fail.
pub fn run_batch(iface: &InterfaceName, protocol: &str, stdin_json: &str) -> i32 {
    let entries: Vec<BatchPeerEntry> = match serde_json::from_str(stdin_json) {
        Ok(v) => v,
        Err(e) => {
            logf!("ERROR: invalid batch JSON: {}", e);
            return 1;
        }
    };
    if entries.is_empty() {
        logf!("Batch mode: no peer entries in stdin JSON");
        return 0;
    }

    logf!(
        "Batch mode: applying rate limits for {} peer(s) on interface {} (protocol={})",
        entries.len(),
        iface,
        protocol
    );

    init_64bit_support();
    let mut failures = 0usize;
    let mut scheduler_set = false;
    let mut apply_count = 0usize;
    let mut remove_count = 0usize;

    for (idx, entry) in entries.iter().enumerate() {
        if let Err(e) = PeerId::try_from(entry.peer.as_str()) {
            logf!("ERROR: batch entry {}: {}", idx, e);
            failures += 1;
            continue;
        }

        let scheduler = entry.scheduler.as_deref().unwrap_or("htb");
        if let Err(e) = crate::validators::validate_scheduler(scheduler) {
            logf!("ERROR: batch entry {}: {}", idx, e);
            failures += 1;
            continue;
        }
        if !scheduler_set {
            set_scheduler_type(scheduler);
            scheduler_set = true;
        } else if scheduler != crate::config::scheduler_type() {
            logf!(
                "WARNING: batch entry {} scheduler {} differs from batch scheduler {}; using {}",
                idx,
                scheduler,
                crate::config::scheduler_type(),
                crate::config::scheduler_type()
            );
        }

        let ips = match crate::validators::parse_allowed_ips(&entry.allowed_ips) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
                logf!(
                    "ERROR: batch entry {}: allowed_ips produced no valid entries",
                    idx
                );
                failures += 1;
                continue;
            }
            Err(e) => {
                logf!("ERROR: batch entry {}: {}", idx, e);
                failures += 1;
                continue;
            }
        };
        let allowed_ip = &ips[0];

        if entry.remove {
            logf!(
                "Batch entry {}/{}: peer={} (remove)",
                idx + 1,
                entries.len(),
                entry.peer
            );
            if remove_peer_shaping(iface, &entry.peer, allowed_ip) != 0 {
                failures += 1;
            } else {
                remove_count += 1;
            }
            continue;
        }

        let upload_rate_original = entry.upload_rate;
        let download_rate_original = entry.download_rate;
        let upload_rate = match validate_rate(entry.upload_rate) {
            Ok(v) => v,
            Err(e) => {
                logf!("ERROR: batch entry {} invalid upload rate: {}", idx, e);
                failures += 1;
                continue;
            }
        };
        let download_rate = match validate_rate(entry.download_rate) {
            Ok(v) => v,
            Err(e) => {
                logf!("ERROR: batch entry {} invalid download rate: {}", idx, e);
                failures += 1;
                continue;
            }
        };

        logf!(
            "Batch entry {}/{}: peer={}, upload={}, download={}",
            idx + 1,
            entries.len(),
            entry.peer,
            upload_rate,
            download_rate
        );

        if apply_peer_shaping(PeerShapingParams {
            iface,
            peer_key: &entry.peer,
            upload_rate,
            download_rate,
            upload_rate_original,
            download_rate_original,
            allowed_ip,
            debug_dump: false,
        }) != 0
        {
            failures += 1;
        } else {
            apply_count += 1;
        }
    }

    if failures > 0 {
        logf!(
            "Batch mode finished with {} failure(s) out of {} peer(s)",
            failures,
            entries.len()
        );
        return 1;
    }
    if remove_count > 0 && apply_count == 0 {
        logf!(
            "Batch mode successfully removed rate limits for {} peer(s) on interface {}",
            remove_count,
            iface
        );
    } else {
        logf!(
            "Batch mode successfully configured rate limiting for {} peer(s) on interface {}",
            apply_count,
            iface
        );
    }
    0
}

fn dump_tc_debug(dev: &str) {
    use crate::config::TC_PATH;

    logf!("=== TC DEBUG: Current configuration on {} ===", dev);
    if let Some(out) = tc_combined(TC_PATH, &["qdisc", "show", "dev", dev]) {
        logf!("Qdisc:\n{}", out);
    }
    if let Some(out) = tc_combined(TC_PATH, &["class", "show", "dev", dev]) {
        logf!("Classes:\n{}", out);
    }
    if let Some(out) = tc_combined(TC_PATH, &["filter", "show", "dev", dev]) {
        logf!("Filters:\n{}", out);
    }
    if let Some(out) = tc_combined(TC_PATH, &["filter", "show", "dev", dev, "parent", "ffff:"]) {
        logf!("Ingress Filters:\n{}", out);
    }
    logf!("=== End TC DEBUG ===");

    let ifb_name = ifb_dev(dev);
    if let Some(out) = tc_combined(TC_PATH, &["qdisc", "show", "dev", ifb_name.as_str()]) {
        if !out.is_empty() {
            logf!("=== TC DEBUG: Current configuration on {} ===", ifb_name);
            logf!("Qdisc:\n{}", out);
            if let Some(out) = tc_combined(TC_PATH, &["class", "show", "dev", ifb_name.as_str()]) {
                logf!("Classes:\n{}", out);
            }
            if let Some(out) = tc_combined(TC_PATH, &["filter", "show", "dev", ifb_name.as_str()]) {
                logf!("Filters:\n{}", out);
            }
            logf!("=== End TC DEBUG for {} ===", ifb_name);
        }
    }
}

fn tc_combined(tc_path: &str, args: &[&str]) -> Option<String> {
    Command::new(tc_path).args(args).output().ok().map(|out| {
        let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
        s.push_str(&String::from_utf8_lossy(&out.stderr));
        s
    })
}
