// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Mirror of Src/traffic_weir/config/config.go.
//
// Constants, runtime-mutable scheduler globals and the SystemCapabilities
// shape. Globals use `OnceLock` + `AtomicBool` so they are settable exactly
// once from main after flag parsing, matching the single-threaded init flow
// of the Go binary.

use std::hash::Hasher;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub const TC_PATH: &str = "/sbin/tc";
pub const LOG_FILE: &str = "traffic-weir.log";
pub const MAX_RATE_32: i64 = 4_194_303; // 32-bit max: ~4.2 Gb/s
pub const MAX_RATE_64: i64 = 4_194_303; // parity with Go: same cap as 32-bit

pub const SCHEDULER_HTB: &str = "htb";
pub const SCHEDULER_HFSC: &str = "hfsc";

/// Linux `IFNAMSIZ` is 16 bytes including the NUL terminator, so device names
/// are capped at 15 characters.
const MAX_IFB_NAME: usize = 15;

/// Format the IFB device name for a given interface. Short names keep the
/// historical Go `"ifb-%s"` form.
///
/// WireGate configuration names may be up to 15 characters, which would make
/// `ifb-<name>` exceed `IFNAMSIZ`; `ip link add` then fails with
/// "name not a valid ifname" and ingress shaping errors out.  Keep the plain
/// `ifb-<name>` form while it fits (so existing devices stay addressable) and
/// fall back to a stable hash-derived suffix for longer names.
pub fn ifb_dev(interface: &str) -> String {
    let direct = format!("ifb-{interface}");
    if direct.len() <= MAX_IFB_NAME {
        return direct;
    }
    // FNV-1a (same algorithm the scheduler uses for class ids) keeps the
    // derived name deterministic across processes and restarts.
    let mut hasher = fnv::FnvHasher::default();
    hasher.write(interface.as_bytes());
    // "ifb-" + 11 hex digits = 15 characters, i.e. exactly IFNAMSIZ - 1.
    format!("ifb-{:011x}", hasher.finish() & 0x0fff_ffff_ffff)
}

static SCHEDULER_TYPE: OnceLock<String> = OnceLock::new();
static SUPPORTS_64BIT: AtomicBool = AtomicBool::new(false);

/// Set the scheduler type exactly once from `main`. The second call is a
/// no-op, matching `schedulerType = ...` reassignments being a last-writer
/// in the Go code (which only happens in the preserve-existing-qdisc path in
/// qdisc.CheckAndSetupRootQdiscWithIPv6).
pub fn set_scheduler_type(kind: &str) {
    // OnceLock::set silently fails after first write, but we want last-writer
    // semantics for the preserve-existing path; fall back to an interior
    // Mutex-like write by using an unsafe cell would break Send/Sync. Instead,
    // track override in a secondary OnceLock with an interior Mutex.
    if SCHEDULER_TYPE.set(kind.to_string()).is_err() {
        override_scheduler_type(kind);
    }
}

pub fn scheduler_type() -> String {
    if let Some(v) = SCHEDULER_OVERRIDE.get() {
        if let Ok(g) = v.lock() {
            if !g.is_empty() {
                return g.clone();
            }
        }
    }
    SCHEDULER_TYPE
        .get()
        .cloned()
        .unwrap_or_else(|| SCHEDULER_HFSC.to_string())
}

static SCHEDULER_OVERRIDE: OnceLock<std::sync::Mutex<String>> = OnceLock::new();

fn override_scheduler_type(kind: &str) {
    let cell = SCHEDULER_OVERRIDE.get_or_init(|| std::sync::Mutex::new(String::new()));
    if let Ok(mut g) = cell.lock() {
        *g = kind.to_string();
    }
}

pub fn set_supports_64bit(v: bool) {
    SUPPORTS_64BIT.store(v, Ordering::SeqCst);
}

pub fn supports_64bit() -> bool {
    SUPPORTS_64BIT.load(Ordering::SeqCst)
}

/// Plain-data mirror of config.SystemCapabilities.
#[derive(Debug, Clone)]
pub struct SystemCapabilities {
    pub supports_64bit_rates: bool,
    pub maximum_rate: i64,
    pub scheduler_type: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifb_dev_format() {
        assert_eq!(ifb_dev("wg0"), "ifb-wg0");
        assert_eq!(ifb_dev("awg1"), "ifb-awg1");
    }

    #[test]
    fn ifb_dev_stays_within_linux_name_limit() {
        // 15-character configuration names are legal WireGate interfaces, but
        // `ifb-` + name would exceed IFNAMSIZ (15) and break `ip link add`.
        let long_name = "a".repeat(15);
        for name in [
            "EXEC_RL_31725",
            "abcdefghijklmno",
            "wireguard-zone1",
            long_name.as_str(),
        ] {
            let ifb = ifb_dev(name);
            assert!(
                ifb.len() <= 15,
                "IFB name {ifb:?} for {name:?} exceeds IFNAMSIZ"
            );
            assert!(ifb.starts_with("ifb-"));
            assert!(
                ifb[4..].chars().all(|c| c.is_ascii_alphanumeric()),
                "IFB suffix must be alphanumeric: {ifb:?}"
            );
        }
    }

    #[test]
    fn ifb_dev_long_names_do_not_collide_on_shared_prefixes() {
        assert_ne!(ifb_dev("EXEC_RL_31725"), ifb_dev("EXEC_RL_31726"));
        assert_eq!(ifb_dev("EXEC_RL_31725"), ifb_dev("EXEC_RL_31725"));
    }
}
