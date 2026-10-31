// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Go-parity log-format functions shared across WireGate Rust binaries.
//!
//! Each crate has its own sink (stdout, file, global logger) but the
//! timestamp format must match the original Go implementation so log
//! normalisers and parsers work correctly regardless of which binary
//! produced the line. This module defines the two format styles used:
//!
//! * `entry_bracket` — torflux's `[2006-01-02 15:04:05] message` format
//! * `line_ldate`   — traffic-weir's `2006/01/02 15:04:05.000000 message`
//!
//! and a small filesystem helper (`ensure_dir`) that both crates use.

use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

// ---------------------------------------------------------------------------
// torflux format — bracket timestamp
// ---------------------------------------------------------------------------

/// Build a single log entry in torflux's bracket format
/// (`[2006-01-02 15:04:05] message`), without a trailing newline.
pub fn format_entry(message: &str) -> String {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    format!("[{ts}] {message}")
}

// ---------------------------------------------------------------------------
// traffic-weir format — Go Ldate|Ltime|Lmicroseconds
// ---------------------------------------------------------------------------

/// Format a single log line in traffic-weir's Go `Ldate|Ltime|Lmicroseconds`
/// layout (`2006/01/02 15:04:05.000000 message\n`).
pub fn format_line(msg: &str) -> String {
    let ts = Local::now().format("%Y/%m/%d %H:%M:%S%.6f");
    format!("{ts} {msg}\n")
}

// ---------------------------------------------------------------------------
// shared filesystem helper
// ---------------------------------------------------------------------------

/// Create a directory tree with mode 0o755 if it does not exist.
pub fn ensure_dir(path: &str) -> io::Result<()> {
    let p = Path::new(path);
    if p.exists() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o755).create(p)
}

// ---------------------------------------------------------------------------
// torflux logger (mirrors logMessage() from Src/torflux/torflux.go)
// ---------------------------------------------------------------------------

pub const LOG_DIR: &str = "./log";
pub const LOG_FILE: &str = "./log/tor_circuit_refresh_log.txt";

/// Log `message` to the torflux log file and, when `to_console` is true, to
/// stdout. When `add_newlines` is true, append 5 blank lines after the entry
/// (matches the Go implementation's separator behaviour at the end of each
/// refresh batch).
pub fn log_message(message: &str, add_newlines: bool, to_console: bool) {
    let entry = format_entry(message);

    if to_console {
        println!("{entry}");
    }

    if let Err(e) = write_entry(&entry, add_newlines) {
        eprintln!("[ERROR] {e}");
    }
}

fn write_entry(entry: &str, add_newlines: bool) -> io::Result<()> {
    ensure_dir(LOG_DIR)?;
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o640)
        .open(LOG_FILE)?;
    writeln!(f, "{entry}")?;
    if add_newlines {
        f.write_all(b"\n\n\n\n\n")?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tests — verify format parity with the Go originals + golden snapshots
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_norm::normalize_timestamps;

    // -- inline format-shape checks (fast) --

    #[test]
    fn bracket_entry_uses_go_format() {
        let entry = format_entry("Bridges fetched");
        assert!(entry.starts_with('['));
        assert_eq!(&entry[20..22], "] ");
        assert_eq!(normalize_timestamps(&entry), "Bridges fetched");
    }

    #[test]
    fn ldate_line_uses_go_microseconds_format() {
        let line = format_line("Starting rate limit");
        assert_eq!(&line[4..5], "/");
        assert_eq!(&line[7..8], "/");
        assert_eq!(&line[19..20], ".");
        assert!(line.ends_with('\n'));
        assert_eq!(normalize_timestamps(&line), "Starting rate limit\n");
    }

    // -- golden / snapshot tests (catch format drift) --

    /// `format_entry` normalized output must match exactly.
    #[test]
    fn format_entry_golden() {
        let entry = format_entry("Bridges fetched");
        let normalized = normalize_timestamps(&entry);
        assert_eq!(
            normalized,
            include_str!("../tests/fixtures/log_entry_golden.txt"),
            "format_entry output changed — golden mismatch"
        );
    }

    /// `format_line` normalized output must match exactly.
    #[test]
    fn format_line_golden() {
        let line = format_line("Starting rate limit");
        let normalized = normalize_timestamps(&line);
        assert_eq!(
            normalized,
            include_str!("../tests/fixtures/log_line_golden.txt"),
            "format_line output changed — golden mismatch"
        );
    }

    /// Full `log_message`-style output (format_entry + writeln!) normalized
    /// must match exactly.
    #[test]
    fn log_message_golden() {
        let entry = format_entry("Test message");
        // write_entry does writeln!(f, "{entry}"), adding one trailing newline.
        let full_output = format!("{entry}\n");
        let normalized = normalize_timestamps(&full_output);
        assert_eq!(
            normalized,
            include_str!("../tests/fixtures/log_full_golden.txt"),
            "log_message output changed — golden mismatch"
        );
    }
}
