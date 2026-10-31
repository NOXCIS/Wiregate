// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Canonical log-timestamp normalisation, re-homed from the removed `parity`
//! crate's `diff_runner` (which compared the Go binaries' output against the
//! Rust ports byte-for-byte). The Go binaries are gone, so live diffing is no
//! longer possible; instead each Rust logger pins its exact output format with
//! a golden-output test that runs its formatted line through this one shared
//! normaliser. That keeps the per-binary log formats provably distinct and
//! Go-accurate while defining the normalisation rules in a single place.
//!
//! Recognised timestamp prefixes:
//!   `2006/01/02 15:04:05.000000 ` (Go `log.Ldate|Ltime|Lmicroseconds`, used by
//!                                  traffic-weir)
//!   `[2006-01-02 15:04:05] `      (torflux bracket style)
//!   `2006-01-02 15:04:05 `        (plain ISO-ish)

/// Replace timestamp-looking prefixes with nothing so wall-clock differences
/// between two runs (or between a sample and a golden expectation) do not
/// produce false positives. Operates line by line, preserving line endings.
pub fn normalize_timestamps(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive('\n') {
        out.push_str(strip_ts(line));
    }
    out
}

fn strip_ts(line: &str) -> &str {
    // "[YYYY-MM-DD HH:MM:SS] "
    if line.starts_with('[') {
        if let Some(end) = line.find("] ") {
            if looks_like_date(&line[1..end]) {
                return &line[end + 2..];
            }
        }
    }
    // "YYYY/MM/DD HH:MM:SS.ffffff " or "YYYY-MM-DD HH:MM:SS "
    let bytes = line.as_bytes();
    if bytes.len() >= 20 && bytes[4].is_ascii_punctuation() && bytes[7].is_ascii_punctuation() {
        if let Some(space) = line[10..].find(' ') {
            let next_space_in_rest = line[10 + space + 1..].find(' ');
            if looks_like_date(&line[..10]) {
                // Move past "YYYY/MM/DD HH:MM:SS[.ffffff] "
                if let Some(sp) = next_space_in_rest {
                    let idx = 10 + space + 1 + sp + 1;
                    return &line[idx..];
                }
            }
        }
    }
    line
}

fn looks_like_date(s: &str) -> bool {
    // Accept YYYY[-/]MM[-/]DD or YYYY-MM-DD HH:MM:SS.
    let b = s.as_bytes();
    if b.len() < 10 {
        return false;
    }
    b[0..4].iter().all(|c| c.is_ascii_digit())
        && (b[4] == b'-' || b[4] == b'/')
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && (b[7] == b'-' || b[7] == b'/')
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_go_style_timestamp() {
        let line = "2025/05/17 08:01:02.123456 Starting rate limit\n";
        assert_eq!(strip_ts(line), "Starting rate limit\n");
    }

    #[test]
    fn strips_bracket_timestamp() {
        let line = "[2025-05-17 08:01:02] Bridges fetched\n";
        assert_eq!(strip_ts(line), "Bridges fetched\n");
    }

    #[test]
    fn leaves_non_timestamped_lines_alone() {
        let line = "ERROR: bad input\n";
        assert_eq!(strip_ts(line), "ERROR: bad input\n");
    }

    #[test]
    fn normalize_handles_multiple_lines() {
        let input = "[2025-05-17 08:01:02] one\n2025/05/17 08:01:02.000001 two\nplain\n";
        assert_eq!(normalize_timestamps(input), "one\ntwo\nplain\n");
    }

    // -- golden / snapshot test — verify full normalisation output --

    /// Full normalisation of a mix of all three timestamp formats plus a plain
    /// line must match the golden fixture exactly.
    #[test]
    fn normalize_timestamps_golden() {
        let input = include_str!("../tests/fixtures/log_norm_input.txt");
        let expected = include_str!("../tests/fixtures/log_norm_output_golden.txt");
        let normalized = normalize_timestamps(input);
        assert_eq!(
            normalized, expected,
            "normalize_timestamps output changed — golden mismatch\n\
             expected:\n{expected}\n\
             got:\n{normalized}"
        );
    }
}
