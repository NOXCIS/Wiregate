// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Integration tests that require a live Linux kernel + `tc` + `ip` + IFB
// module. Gated behind the `linux-tc` feature so `cargo test` on a
// dev laptop stays quiet. In CI these run inside the tester docker image
// (Src/traffic_weir/docker/Dockerfile.tester).
//
// Port of Src/traffic_weir/tests/integration_test.go + htb_test.go +
// hfsc_test.go. Cake is explicitly NOT supported (same as Go) and must be
// rejected.

#![cfg(feature = "linux-tc")]

mod common;
use common::{bin_exists, nuke, output_as_string, run_traffic_weir};

const IFACE: &str = "lo";

fn require_bin() -> bool {
    if !bin_exists() {
        eprintln!("skipping: traffic-weir binary not built");
        return false;
    }
    true
}

#[test]
fn end_to_end_htb_workflow() {
    if !require_bin() {
        return;
    }
    nuke(IFACE);

    let peer = "test_peer_e2e";
    let ip = "127.0.0.100/32";

    let setup = run_traffic_weir(&[
        "-interface",
        IFACE,
        "-peer",
        peer,
        "-upload-rate",
        "1000",
        "-download-rate",
        "2000",
        "-scheduler",
        "htb",
        "-allowed-ips",
        ip,
    ]);
    assert!(
        setup.status.success(),
        "setup: {}",
        output_as_string(&setup)
    );

    let show = std::process::Command::new("tc")
        .args(["qdisc", "show", "dev", IFACE])
        .output()
        .expect("tc");
    let stdout = String::from_utf8_lossy(&show.stdout);
    assert!(stdout.contains("htb"), "expected htb qdisc, got: {stdout}");

    let remove = run_traffic_weir(&[
        "-interface",
        IFACE,
        "-peer",
        peer,
        "-upload-rate",
        "4194303",
        "-download-rate",
        "4194303",
        "-scheduler",
        "htb",
        "-allowed-ips",
        ip,
        "-remove",
    ]);
    assert!(
        remove.status.success(),
        "remove: {}",
        output_as_string(&remove)
    );

    let nuke = run_traffic_weir(&["-interface", IFACE, "-nuke"]);
    assert!(nuke.status.success(), "nuke: {}", output_as_string(&nuke));
}

#[test]
fn htb_then_hfsc_on_different_peers() {
    if !require_bin() {
        return;
    }
    nuke(IFACE);

    let htb = run_traffic_weir(&[
        "-interface",
        IFACE,
        "-peer",
        "test_peer_htb_workflow",
        "-upload-rate",
        "1000",
        "-download-rate",
        "2000",
        "-scheduler",
        "htb",
        "-allowed-ips",
        "127.0.0.101/32",
    ]);
    assert!(htb.status.success(), "htb: {}", output_as_string(&htb));

    // HFSC should be rejected (or preserved, depending on state) because the
    // qdisc is already HTB with active peers. Either way the binary exits 0.
    let hfsc = run_traffic_weir(&[
        "-interface",
        IFACE,
        "-peer",
        "test_peer_hfsc_workflow",
        "-upload-rate",
        "1500",
        "-download-rate",
        "3000",
        "-scheduler",
        "hfsc",
        "-allowed-ips",
        "127.0.0.102/32",
    ]);
    assert!(hfsc.status.success(), "hfsc: {}", output_as_string(&hfsc));
}

#[test]
fn cake_scheduler_is_rejected() {
    if !require_bin() {
        return;
    }
    nuke(IFACE);

    let cake = run_traffic_weir(&[
        "-interface",
        IFACE,
        "-peer",
        "test_peer_cake_workflow",
        "-upload-rate",
        "2000",
        "-download-rate",
        "4000",
        "-scheduler",
        "cake",
        "-allowed-ips",
        "127.0.0.103/32",
    ]);
    assert!(!cake.status.success(), "cake should be rejected");
}

#[test]
fn nonexistent_interface_fails() {
    if !require_bin() {
        return;
    }
    let out = run_traffic_weir(&[
        "-interface",
        "nonexistent_dummy_xyz",
        "-peer",
        "test_peer_error",
        "-upload-rate",
        "1000",
        "-download-rate",
        "2000",
        "-scheduler",
        "htb",
        "-allowed-ips",
        "127.0.0.130/32",
    ]);
    assert!(!out.status.success(), "expected failure on bogus interface");
}

#[test]
fn missing_required_flags_fails() {
    if !require_bin() {
        return;
    }
    let cases: &[&[&str]] = &[
        // Missing interface.
        &[
            "-peer",
            "test_peer",
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.141/32",
        ],
        // Missing peer.
        &[
            "-interface",
            IFACE,
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.142/32",
        ],
        // Invalid scheduler.
        &[
            "-interface",
            IFACE,
            "-peer",
            "test_peer",
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "invalid",
            "-allowed-ips",
            "127.0.0.143/32",
        ],
    ];
    for args in cases {
        let out = run_traffic_weir(args);
        assert!(!out.status.success(), "expected failure for {args:?}");
    }
}

#[test]
fn stress_rapid_setup_teardown() {
    if !require_bin() {
        return;
    }
    nuke(IFACE);
    for i in 0..10 {
        let peer = format!("test_peer_stress_{i}");
        let ip = format!("127.0.0.{}/32", 120 + i);
        let up = run_traffic_weir(&[
            "-interface",
            IFACE,
            "-peer",
            &peer,
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            &ip,
        ]);
        let _ = output_as_string(&up);

        let down = run_traffic_weir(&[
            "-interface",
            IFACE,
            "-peer",
            &peer,
            "-upload-rate",
            "4194303",
            "-download-rate",
            "4194303",
            "-scheduler",
            "htb",
            "-allowed-ips",
            &ip,
            "-remove",
        ]);
        let _ = output_as_string(&down);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
