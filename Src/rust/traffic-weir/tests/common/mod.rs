// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Shared test helpers - port of Src/traffic_weir/tests/test_helper.go
// Integration tests spawn the built binary as a blackbox so they exercise
// argv parsing, exit codes and log output the same way production does.

#![allow(dead_code)] // helpers are consumed across multiple #[cfg(linux-tc)] files

use std::path::PathBuf;
use std::process::{Command, Output};

/// Absolute path to the built `traffic-weir` binary. Prefers release, falls
/// back to debug. Matches `/app/traffic-weir` in the Go tests when running in
/// the test docker image; for local `cargo test` this resolves to
/// `target/{debug,release}/traffic-weir`.
pub fn bin_path() -> PathBuf {
    if let Ok(p) = std::env::var("TRAFFIC_WEIR_BIN") {
        return PathBuf::from(p);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest.parent().expect("workspace root");
    for sub in ["release", "debug"] {
        let p = workspace.join("target").join(sub).join("traffic-weir");
        if p.is_file() {
            return p;
        }
    }
    workspace.join("target/debug/traffic-weir")
}

pub fn run_traffic_weir(args: &[&str]) -> Output {
    Command::new(bin_path())
        .args(args)
        .output()
        .expect("spawn traffic-weir")
}

pub fn output_as_string(out: &Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    s
}

/// Best-effort: nuke traffic control on an interface so subsequent tests
/// start clean. Ignores failures so a bad state does not fail later tests.
pub fn nuke(interface: &str) {
    let _ = Command::new(bin_path())
        .args(["-interface", interface, "-nuke"])
        .status();
}

/// Create a dummy interface for tc experiments. No-op (logged) if it exists.
#[cfg(feature = "linux-tc")]
pub fn setup_dummy(name: &str) {
    let _ = Command::new("ip")
        .args(["link", "add", name, "type", "dummy"])
        .status();
    let _ = Command::new("ip")
        .args(["link", "set", name, "up"])
        .status();
}

#[cfg(feature = "linux-tc")]
pub fn teardown_dummy(name: &str) {
    let _ = Command::new("ip").args(["link", "del", name]).status();
}

pub fn bin_exists() -> bool {
    bin_path().is_file()
}
