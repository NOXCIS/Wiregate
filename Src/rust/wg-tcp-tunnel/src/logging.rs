// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Logging bridge. Mirrors `main.cpp:319-330` which maps the `-v`/`-q` counter
//! pair to Boost.Log trivial severity filters. We apply the same mapping to
//! `tracing::Level`.
//!
//! Also honors `RUST_LOG`: if set, the environment filter takes precedence
//! (useful for ad-hoc debugging inside containers). Without `RUST_LOG`, the
//! verbosity counters are the single source of truth.

use tracing::Level;
use tracing_subscriber::{fmt, EnvFilter};

/// Convert a signed `verbose - quiet` count to the same severity thresholds the
/// C++ binary uses. Matches `main.cpp:319-330` one-to-one.
pub fn level_for_count(count: i32) -> Level {
    match count {
        i32::MIN..=-1 => Level::ERROR,
        0 => Level::WARN,
        1 => Level::INFO,
        2 => Level::DEBUG,
        _ => Level::TRACE,
    }
}

/// Install a tracing subscriber driven by the `-v`/`-q` count, falling back to
/// `RUST_LOG` if set. Safe to call exactly once at process startup.
pub fn init(count: i32, systemd: bool) {
    let level = level_for_count(count);
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level.to_string()));

    let builder = fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr);

    if systemd {
        builder.without_time().init();
    } else {
        builder.init();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbosity_mapping_matches_cpp() {
        assert_eq!(level_for_count(-5), Level::ERROR);
        assert_eq!(level_for_count(-1), Level::ERROR);
        assert_eq!(level_for_count(0), Level::WARN);
        assert_eq!(level_for_count(1), Level::INFO);
        assert_eq!(level_for_count(2), Level::DEBUG);
        assert_eq!(level_for_count(3), Level::TRACE);
        assert_eq!(level_for_count(99), Level::TRACE);
    }
}
