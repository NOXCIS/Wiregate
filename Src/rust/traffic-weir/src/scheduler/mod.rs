// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Per-peer class creation, rate validation and 64-bit rate detection.
//
// Mirrors Src/traffic_weir/scheduler/scheduler.go. The global mutex is kept
// (via Mutex<()> static) to match the Go behaviour, even though the CLI is
// single-threaded today.

pub mod filters;
pub mod removal;

use std::process::Command;
use std::sync::Mutex;

use crate::config::{
    scheduler_type, set_supports_64bit, supports_64bit, SystemCapabilities, MAX_RATE_32,
    MAX_RATE_64, SCHEDULER_HFSC, TC_PATH,
};
use crate::logf;

pub use filters::{
    add_default_filter_on_device, add_passthrough_filter, parse_filter_output,
    parse_filter_output_with_info, remove_filter, setup_ipv6_filters, try_add_filters_for_ip,
    FilterInfo,
};
pub use removal::{peer_to_class_base, remove_peer_rate_limit_on_device};

static SCHEDULER_MUTEX: Mutex<()> = Mutex::new(());

/// Port of `CreateClass` in Src/traffic_weir/scheduler/scheduler.go.
///
/// `class_id` arrives in the format `1:NNN` where the suffix is hex; we
/// reformat it to the canonical 4-digit hex form `1:%04x` before issuing the
/// tc command, matching the Go implementation.
pub fn create_class(dev: &str, class_id: &str, rate_kbps: i64) -> Result<(), String> {
    let _guard = SCHEDULER_MUTEX.lock().map_err(|e| e.to_string())?;
    logf!("Acquired scheduler lock for device {}", dev);

    if rate_kbps <= 0 {
        return Err(format!(
            "invalid rate for class creation: rate must be positive, got {rate_kbps}"
        ));
    }
    let rate_bits = rate_kbps * 1000; // Kb/s -> bits/s

    let (prefix, suffix) = class_id
        .split_once(':')
        .ok_or_else(|| "invalid class ID format: must be in format 'handle:number'".to_string())?;
    if prefix.is_empty() {
        return Err("invalid class ID format: must be in format 'handle:number'".to_string());
    }
    let class_num =
        i64::from_str_radix(suffix, 16).map_err(|e| format!("invalid class number: {e}"))?;
    let class_id_hex = format!("1:{class_num:04x}");
    logf!(
        "Creating class on device {} with classID {} and rate {} Kbps",
        dev,
        class_id_hex,
        rate_kbps
    );

    let kind = scheduler_type();
    match kind.as_str() {
        SCHEDULER_HFSC => {
            let rate_arg = format!("{rate_bits}bit");
            let change = [
                "class",
                "change",
                "dev",
                dev,
                "parent",
                "1:1",
                "classid",
                class_id_hex.as_str(),
                "hfsc",
                "ls",
                "rate",
                rate_arg.as_str(),
                "ul",
                "rate",
                rate_arg.as_str(),
            ];
            if !tc_ok(&change) {
                let add = [
                    "class",
                    "add",
                    "dev",
                    dev,
                    "parent",
                    "1:1",
                    "classid",
                    class_id_hex.as_str(),
                    "hfsc",
                    "ls",
                    "rate",
                    rate_arg.as_str(),
                    "ul",
                    "rate",
                    rate_arg.as_str(),
                ];
                let (ok, output) = tc_capture(&add);
                if !ok {
                    return Err(format!(
                        "failed to add hfsc traffic class on {dev}: \nOutput: {output}"
                    ));
                }
            }
        }
        _ => {
            let rate_arg = format!("{rate_bits}bit");
            let change = [
                "class",
                "change",
                "dev",
                dev,
                "parent",
                "1:1",
                "classid",
                class_id_hex.as_str(),
                "htb",
                "rate",
                rate_arg.as_str(),
                "burst",
                "15k",
                "ceil",
                rate_arg.as_str(),
            ];
            if !tc_ok(&change) {
                let add = [
                    "class",
                    "add",
                    "dev",
                    dev,
                    "parent",
                    "1:1",
                    "classid",
                    class_id_hex.as_str(),
                    "htb",
                    "rate",
                    rate_arg.as_str(),
                    "burst",
                    "15k",
                    "ceil",
                    rate_arg.as_str(),
                ];
                let (ok, output) = tc_capture(&add);
                if !ok {
                    return Err(format!(
                        "failed to add htb traffic class on {dev}: \nOutput: {output}"
                    ));
                }
            }
        }
    }
    logf!(
        "Successfully created class {} on device {}",
        class_id_hex,
        dev
    );
    Ok(())
}

/// Port of `ValidateRate`. `0` ("unlimited") becomes the current cap.
pub fn validate_rate(rate: i64) -> Result<i64, String> {
    if rate < 0 {
        return Err("rate cannot be negative".to_string());
    }
    let max_rate = if supports_64bit() {
        MAX_RATE_64
    } else {
        MAX_RATE_32
    };
    if rate == 0 {
        return Ok(max_rate);
    }
    if rate > max_rate {
        return Err(format!(
            "rate {rate} exceeds maximum supported rate {max_rate}"
        ));
    }
    Ok(rate)
}

/// Port of `Detect64BitSupport`. Best-effort: tries to create a class with a
/// rate above the 32-bit cap on `lo` and examines the error wording. Cleans
/// up the test class unconditionally.
pub fn detect_64bit_support() -> bool {
    let test_rate = MAX_RATE_32 + 1;
    let rate_arg = format!("{}bit", test_rate * 1000);
    let (ok, output) = tc_capture(&[
        "class",
        "add",
        "dev",
        "lo",
        "parent",
        "1:",
        "classid",
        "1:999",
        "htb",
        "rate",
        rate_arg.as_str(),
    ]);
    let _ = tc_capture(&["class", "del", "dev", "lo", "classid", "1:999"]);
    if !ok && (output.contains("invalid rate") || output.contains("overflow")) {
        logf!("Detected 32-bit rate limit support");
        return false;
    }
    logf!("Detected 64-bit rate limit support");
    true
}

pub fn get_system_capabilities() -> SystemCapabilities {
    let max = if supports_64bit() {
        MAX_RATE_64
    } else {
        MAX_RATE_32
    };
    SystemCapabilities {
        supports_64bit_rates: supports_64bit(),
        maximum_rate: max,
        scheduler_type: scheduler_type(),
    }
}

/// Set 64-bit support based on a live probe. Idempotent; safe to call more
/// than once.
pub fn init_64bit_support() {
    set_supports_64bit(detect_64bit_support());
}

// ---- helpers ----------------------------------------------------------

fn tc_ok(args: &[&str]) -> bool {
    let (ok, _) = tc_capture(args);
    ok
}

fn tc_capture(args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new(TC_PATH);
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
