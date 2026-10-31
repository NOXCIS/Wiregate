// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Pure-logic unit tests - port of Src/traffic_weir/tests/unit_test.go using
// the production validators instead of the Go tests' inlined re-implementations.

use traffic_weir::validators::{
    validate_protocol, validate_scheduler, AllowedIp, InterfaceName, PeerId,
};

#[test]
fn rate_validation_bounds() {
    // Mirror Src/traffic_weir/tests/unit_test.go TestUnitRateValidation.
    // We call the production validator so the test is sensitive to real drift.
    // ValidateRate returns Ok for 0 (unlimited) and for positive rates up to
    // the current cap; negative or over-cap rates are rejected.
    traffic_weir::config::set_supports_64bit(false); // 32-bit cap = 4_194_303
    for (rate, want_ok) in [
        (0i64, true),
        (1000, true),
        (4_194_303, true),
        (-1, false),
        (999_999_999, false),
    ] {
        let got = traffic_weir::scheduler::validate_rate(rate).is_ok();
        assert_eq!(got, want_ok, "rate={rate}");
    }
}

#[test]
fn ip_validation_accepts_ipv4_and_ipv6_cidr() {
    // Mirror TestUnitIPValidation. We accept bare IPs too (Go's net.ParseIP does).
    assert!(AllowedIp::try_from("127.0.0.1/32").is_ok());
    assert!(AllowedIp::try_from("::1/128").is_ok());
    assert!(AllowedIp::try_from("invalid-ip").is_err());
    assert!(AllowedIp::try_from("").is_err());
    assert!(AllowedIp::try_from("127.0.0.1").is_ok()); // bare IP
}

#[test]
fn scheduler_validation_rejects_unsupported_kinds() {
    assert!(validate_scheduler("htb").is_ok());
    assert!(validate_scheduler("hfsc").is_ok());
    assert!(validate_scheduler("cake").is_err());
    assert!(validate_scheduler("").is_err());
    assert!(validate_scheduler("HTB").is_err()); // case-sensitive
    assert!(validate_scheduler("htb; rm -rf /").is_err());
    assert!(validate_scheduler("../../../etc/passwd").is_err());
}

#[test]
fn peer_id_rejects_dangerous_chars() {
    assert!(PeerId::try_from("test_peer").is_ok());
    assert!(PeerId::try_from("").is_err());
    assert!(PeerId::try_from("test_peer;rm -rf /").is_err());
    assert!(PeerId::try_from("../../../etc/passwd").is_err());
    assert!(PeerId::try_from("test_peer | cat /etc/passwd").is_err());
    assert!(PeerId::try_from("test_peer`whoami`").is_err());
    assert!(PeerId::try_from("test_peer$(id)").is_err());
    assert!(PeerId::try_from("test_peer\nrm -rf /").is_err());
    assert!(PeerId::try_from("test_peer\tcat /etc/passwd").is_err());
    assert!(PeerId::try_from("test_peer>/tmp/test").is_err());
}

#[test]
fn interface_name_rules() {
    assert!(InterfaceName::try_from("lo").is_ok());
    assert!(InterfaceName::try_from("eth0").is_ok());
    assert!(InterfaceName::try_from("").is_err());
    assert!(InterfaceName::try_from("lo;rm -rf /").is_err());
    assert!(InterfaceName::try_from("../../../etc/passwd").is_err());
    assert!(InterfaceName::try_from("0eth").is_err()); // must start with letter
    assert!(InterfaceName::try_from("a".repeat(16).as_str()).is_err()); // >15 chars
}

#[test]
fn protocol_validation() {
    assert!(validate_protocol("wg").is_ok());
    assert!(validate_protocol("awg").is_ok());
    assert!(validate_protocol("").is_err()); // Go: treated as error in main
    assert!(validate_protocol("invalid").is_err());
    assert!(validate_protocol("WG").is_err()); // case-sensitive
    assert!(validate_protocol("wg; rm -rf /").is_err());
}
