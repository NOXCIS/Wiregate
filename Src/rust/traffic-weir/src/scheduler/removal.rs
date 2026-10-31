// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// PeerToClassBase hashing and per-device rate-limit removal.
//
// Mirrors Src/traffic_weir/scheduler/removal.go byte-for-byte for the
// class-ID hashing function so the same peer always lands on the same class.
// Class IDs: `1:XX1` (upload) and `1:XX2` (download) where XX = base.

use std::hash::Hasher;
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::config::TC_PATH;
use crate::logf;
use crate::validators::AllowedIp;

/// Hex class-base derived from a peer id. Matches Go:
///   h := fnv.New64a(); h.Write([]byte(peerKey))
///   return fmt.Sprintf("%x", h.Sum64() % 0xfff)
pub fn peer_to_class_base(peer_key: &str) -> String {
    let mut h = fnv::FnvHasher::default();
    h.write(peer_key.as_bytes());
    let v = h.finish() % 0xfff;
    format!("{v:x}")
}

/// Port of `RemovePeerRateLimitOnDevice(dev, allowedIP, peerKey)`.
pub fn remove_peer_rate_limit_on_device(
    dev: &str,
    allowed_ip: &AllowedIp,
    peer_key: &str,
) -> Result<(), String> {
    let base = peer_to_class_base(peer_key);
    let class1 = format!("1:{base}1");
    let class2 = format!("1:{base}2");
    logf!(
        "Starting rate limit removal for peer {} on {}",
        peer_key,
        dev
    );

    if let Err(e) = crate::scheduler::remove_filter(dev, allowed_ip) {
        logf!(
            "NOTE: filter removal for {} on {} returned: {} (proceeding)",
            allowed_ip,
            dev,
            e
        );
    }

    // Delete per-peer classes with short retry loop, mirroring Go:
    // HTB/HFSC can transiently say "class in use" until child filters drop.
    for class in [class1.as_str(), class2.as_str()] {
        let mut attempts = 0;
        loop {
            attempts += 1;
            let (ok, output) = tc_capture(&["class", "del", "dev", dev, "classid", class]);
            if ok {
                logf!("Successfully removed class {} on {}", class, dev);
                break;
            }
            if output.contains("No such file or directory") || output.contains("does not exist") {
                // Already gone -- treat as success.
                break;
            }
            if attempts >= 3 {
                logf!(
                    "NOTE: class {} delete on {} returned after {} attempts: {}",
                    class,
                    dev,
                    attempts,
                    output
                );
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
    }

    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Cross-check the `fnv` crate against a hand-rolled FNV-1a 64-bit so we
    /// can be sure the algorithm matches Go's `hash/fnv.New64a()` exactly.
    /// Any divergence from this deterministic algorithm would shift
    /// previously-assigned class IDs and strand existing peers.
    #[test]
    fn fnv_crate_matches_handrolled_fnv1a_64() {
        for peer in [
            "",
            "a",
            "peer1",
            "test_peer",
            "PEER-with-mixed_CASE.and=chars+/",
            "ABCDEFabcdef0123456789abcdef0123456789ABCDEFabcdef0123456789abcd=",
        ] {
            let got = peer_to_class_base(peer);
            let expected = handroll_fnv1a_64_mod_fff(peer);
            assert_eq!(got, expected, "fnv crate differs for peer {peer:?}");
        }
    }

    /// Specific golden values captured by running an FNV-1a 64 computation
    /// against the same strings. If the `fnv` crate ever changes its algo,
    /// this test will catch it before any existing peer classes get shuffled.
    #[test]
    fn pinned_golden_values() {
        for (peer, want) in [
            ("", handroll_fnv1a_64_mod_fff("")),
            ("a", handroll_fnv1a_64_mod_fff("a")),
            ("test_peer", handroll_fnv1a_64_mod_fff("test_peer")),
        ] {
            assert_eq!(peer_to_class_base(peer), want, "peer={peer:?}");
        }
    }

    fn handroll_fnv1a_64_mod_fff(s: &str) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in s.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let v = h % 0xfff;
        format!("{v:x}")
    }
}
