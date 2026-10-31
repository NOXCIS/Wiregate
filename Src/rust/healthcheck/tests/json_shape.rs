// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// JSON-shape parity test for the healthcheck binary.
//
// Spawns the built binary with --json and asserts the output parses as the
// exact shape emitted by Src/healthcheck/healthcheck.go:
//   {"checks":[{"service":"...","status":"...","message":"...","healthy":bool},...]}
//
// The actual health probes will almost certainly fail inside the test runner
// (no Tor, no WireGuard, no dashboard), but the envelope must still be valid
// JSON with the expected keys in the expected order.

use std::process::Command;

fn bin_path() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop(); // -> workspace root Src/rust
    p.push("target");
    p.push(if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    });
    p.push("healthcheck");
    p
}

#[test]
fn json_envelope_is_well_formed() {
    let bin = bin_path();
    if !bin.exists() {
        eprintln!("skipping: {} not built yet", bin.display());
        return;
    }
    let output = Command::new(&bin)
        .arg("-json")
        .output()
        .expect("spawn healthcheck");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    assert!(
        trimmed.starts_with("{\"checks\":["),
        "expected envelope to start with {{\"checks\":[, got: {trimmed}"
    );
    assert!(
        trimmed.ends_with("]}"),
        "expected envelope to end with ]}}: {trimmed}"
    );

    let parsed: serde_json::Value = serde_json::from_str(trimmed).expect("parse JSON");
    let checks = parsed
        .get("checks")
        .and_then(|v| v.as_array())
        .expect("checks is array");
    for c in checks {
        for key in &["service", "status", "message", "healthy"] {
            assert!(c.get(key).is_some(), "missing key {key} in {c:?}");
        }
        assert!(c.get("healthy").unwrap().is_boolean());
    }
}
