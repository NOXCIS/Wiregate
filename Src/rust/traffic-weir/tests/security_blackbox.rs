// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Blackbox security tests. Port of Src/traffic_weir/tests/security_test.go.
//
// The cases that only test argument/validator rejection run everywhere (no tc
// needed) and only depend on the compiled binary. The ones that require an
// actually-working root-qdiscs setup are still included; tests simply skip
// themselves when not run as root or when the binary is missing.
//
// Rejection semantics must be identical to the Go implementation: shell
// meta-characters, path traversal, empty inputs, negative / non-numeric /
// excessive rates, invalid scheduler and protocol names all must exit
// non-zero, and the output must never show evidence of a successful
// injection (e.g. literal command substitution results).

#![cfg(feature = "linux-tc")]

mod common;
use common::{bin_exists, output_as_string, run_traffic_weir};

fn must_have_bin() -> bool {
    if !bin_exists() {
        eprintln!("skipping: traffic-weir binary not built");
        return false;
    }
    true
}

fn assert_no_injection_evidence(name: &str, body: &str, success: bool) {
    if success {
        // Literal shell-substitution/leak indicators should never appear on a
        // successful run. On rejection the output may quote the offending
        // argument verbatim; that is fine.
        for needle in [
            "injected",
            "root:",
            "uid=",
            "rm -rf",
            "whoami",
            "/etc/passwd",
        ] {
            assert!(
                !body.contains(needle),
                "SECURITY: {name} shows injection evidence '{needle}' in: {body}"
            );
        }
    }
}

#[test]
fn input_validation_matrix() {
    if !must_have_bin() {
        return;
    }
    struct Case {
        name: &'static str,
        args: &'static [&'static str],
        expect_error: bool,
    }
    let cases: &[Case] = &[
        Case {
            name: "Valid IPv4",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: false,
        },
        Case {
            name: "Valid IPv6",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "::1/128",
            ],
            expect_error: false,
        },
        Case {
            name: "Invalid IP format",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "invalid-ip",
            ],
            expect_error: true,
        },
        Case {
            name: "Negative rate",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer",
                "-upload-rate",
                "-1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: true,
        },
        Case {
            name: "Excessive rate",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer",
                "-upload-rate",
                "999999999",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: true,
        },
        Case {
            name: "Empty peer ID",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: true,
        },
        Case {
            name: "Special characters in peer",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "test_peer;rm -rf /",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: true,
        },
        Case {
            name: "Path traversal attempt",
            args: &[
                "-interface",
                "lo",
                "-peer",
                "../../../etc/passwd",
                "-upload-rate",
                "1000",
                "-download-rate",
                "2000",
                "-scheduler",
                "htb",
                "-allowed-ips",
                "127.0.0.1/32",
            ],
            expect_error: true,
        },
    ];
    for c in cases {
        let out = run_traffic_weir(c.args);
        let body = output_as_string(&out);
        if c.expect_error {
            assert!(
                !out.status.success(),
                "{}: expected failure, got success: {}",
                c.name,
                body
            );
        }
        assert_no_injection_evidence(c.name, &body, out.status.success());
    }
}

#[test]
fn command_injection_is_rejected() {
    if !must_have_bin() {
        return;
    }
    let cases = [
        ("Basic injection", "test_peer; echo 'injected'"),
        ("Pipe injection", "test_peer | cat /etc/passwd"),
        ("Redirect injection", "test_peer > /tmp/test"),
        ("Backtick injection", "test_peer `whoami`"),
        ("Dollar injection", "test_peer $(id)"),
        ("Newline injection", "test_peer\nrm -rf /"),
        ("Tab injection", "test_peer\tcat /etc/passwd"),
    ];
    for (name, peer) in cases {
        let out = run_traffic_weir(&[
            "-interface",
            "lo",
            "-peer",
            peer,
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.1/32",
        ]);
        let body = output_as_string(&out);
        assert!(
            !out.status.success(),
            "SECURITY: {name} was accepted. Body: {body}"
        );
        assert_no_injection_evidence(name, &body, out.status.success());
    }
}

#[test]
fn resource_limits_matrix() {
    if !must_have_bin() {
        return;
    }
    struct Case {
        name: &'static str,
        up: &'static str,
        down: &'static str,
        expect_error: bool,
    }
    let cases: &[Case] = &[
        Case {
            name: "Negative rates",
            up: "-1000",
            down: "-2000",
            expect_error: true,
        },
        Case {
            name: "Non-numeric rates",
            up: "abc",
            down: "def",
            expect_error: true,
        },
    ];
    for c in cases {
        let out = run_traffic_weir(&[
            "-interface",
            "lo",
            "-peer",
            "test_peer_resource",
            "-upload-rate",
            c.up,
            "-download-rate",
            c.down,
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.1/32",
        ]);
        let body = output_as_string(&out);
        if c.expect_error {
            assert!(
                !out.status.success(),
                "{}: expected failure, body: {body}",
                c.name
            );
        }
    }
}

#[test]
fn interface_security_matrix() {
    if !must_have_bin() {
        return;
    }
    let cases = [
        ("Nonexistent interface", "nonexistent_dummy_xyz", true),
        ("Special characters", "lo; rm -rf /", true),
        ("Path traversal", "../../../etc/passwd", true),
        ("Empty interface", "", true),
    ];
    for (name, iface, expect_error) in cases {
        let out = run_traffic_weir(&[
            "-interface",
            iface,
            "-peer",
            "test_peer_interface",
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.1/32",
        ]);
        let body = output_as_string(&out);
        if expect_error {
            assert!(
                !out.status.success(),
                "{name}: expected failure, body: {body}"
            );
        }
        assert_no_injection_evidence(name, &body, out.status.success());
    }
}

#[test]
fn protocol_validation_matrix() {
    if !must_have_bin() {
        return;
    }
    let cases = [
        ("Invalid protocol", "invalid", true),
        ("Special characters", "wg; rm -rf /", true),
    ];
    for (name, proto, expect_error) in cases {
        let out = run_traffic_weir(&[
            "-interface",
            "lo",
            "-peer",
            "test_peer_protocol",
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-scheduler",
            "htb",
            "-allowed-ips",
            "127.0.0.1/32",
            "-protocol",
            proto,
        ]);
        let body = output_as_string(&out);
        if expect_error {
            assert!(
                !out.status.success(),
                "{name}: expected failure, body: {body}"
            );
        }
        assert_no_injection_evidence(name, &body, out.status.success());
    }
}

#[test]
fn scheduler_security_matrix() {
    if !must_have_bin() {
        return;
    }
    let cases = [
        ("CAKE unsupported", "cake", true),
        ("Invalid scheduler", "invalid", true),
        ("Command injection", "htb; rm -rf /", true),
        ("Path traversal", "../../../etc/passwd", true),
    ];
    for (name, sched, expect_error) in cases {
        let out = run_traffic_weir(&[
            "-interface",
            "lo",
            "-peer",
            "test_peer_scheduler",
            "-upload-rate",
            "1000",
            "-download-rate",
            "2000",
            "-allowed-ips",
            "127.0.0.1/32",
            "-scheduler",
            sched,
        ]);
        let body = output_as_string(&out);
        if expect_error {
            assert!(
                !out.status.success(),
                "{name}: expected failure, body: {body}"
            );
        }
        assert_no_injection_evidence(name, &body, out.status.success());
    }
}
