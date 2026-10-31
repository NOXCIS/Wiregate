// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Golden parser tests for `tc filter show` output.
//
// Captures both the flower and u32 output shapes that RemoveFilter and
// parse_filter_output_with_info must handle. If tc ever changes its output
// format these tests will catch it before the live `-remove` code path does.

use traffic_weir::scheduler::{parse_filter_output, parse_filter_output_with_info};

const FLOWER_OUTPUT: &str = "\
filter parent 1: protocol ip pref 1 flower chain 0
filter parent 1: protocol ip pref 1 flower chain 0 handle 0x1 classid 1:abc1
  eth_type ipv4
  src_ip 10.0.0.1
filter parent 1: protocol ip pref 1 flower chain 0 handle 0x2 classid 1:abc2
  eth_type ipv4
  dst_ip 10.0.0.1
filter parent 1: protocol ip pref 9999 u32 chain 0
filter parent 1: protocol ip pref 9999 u32 chain 0 fh 800::800 order 2048 key ht 800 bkt 0 flowid 1:99 not_in_hw
  match 0a000002/ffffffff at 12
";

// u32 filter output where tc happens to render the IP in dotted form
// (iproute2 does this when the filter was installed via `match ip src
// 10.0.0.2/32` rather than a raw hex key).
const U32_OUTPUT: &str = "\
filter parent 1: protocol ip pref 1 u32 chain 0
filter parent 1: protocol ip pref 1 u32 chain 0 fh 800::800 order 2048 key ht 800 bkt 0 flowid 1:abc1 not_in_hw
  match 10.0.0.2/32 at 12
";

#[test]
fn parses_flower_matching_src() {
    let handles = parse_filter_output(FLOWER_OUTPUT, "10.0.0.1");
    // Both filter lines carry the target IP on the handle line (flower), so
    // both handles should be returned.
    assert_eq!(handles.len(), 2, "expected 2 handles, got {handles:?}");
    assert!(handles.iter().all(|h| h.starts_with("0x")));
}

#[test]
fn parses_u32_matching_via_continuation_line() {
    let filters = parse_filter_output_with_info(U32_OUTPUT, "10.0.0.2");
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0].kind, "u32");
    assert_eq!(filters[0].priority, "1");
    assert_eq!(filters[0].handle, "800::800");
}

#[test]
fn returns_empty_when_no_match() {
    assert!(parse_filter_output(FLOWER_OUTPUT, "198.51.100.5").is_empty());
    assert!(parse_filter_output_with_info(U32_OUTPUT, "198.51.100.5").is_empty());
}

#[test]
fn parses_src_and_dst_fields() {
    let v4 = "\
filter parent 1: protocol ip pref 1 flower chain 0 handle 0x5 classid 1:5
  src 192.0.2.10
";
    let handles = parse_filter_output(v4, "192.0.2.10");
    assert_eq!(handles, vec!["0x5"]);

    let v4dst = "\
filter parent 1: protocol ip pref 1 u32 chain 0 fh 800::805 order 2048 key ht 800 bkt 0 flowid 1:5
  match dst 192.0.2.20
";
    let handles = parse_filter_output(v4dst, "192.0.2.20");
    assert_eq!(handles, vec!["800::805"]);
}
