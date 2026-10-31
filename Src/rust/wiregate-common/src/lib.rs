// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Shared helpers for the WireGate Rust binaries.
//!
//! Previously these modules were copied verbatim into each crate (`flags.rs`
//! in healthcheck/torflux/traffic-weir, `tor_proto.rs` in healthcheck/torflux).
//! Hosting them in one library crate removes that duplication and keeps the
//! Go-parity behaviour (flag parsing wording, Tor control-port dance) defined
//! in exactly one place. As a library, unused `pub` items are not reported as
//! dead code, so the per-file `#![allow(dead_code)]` shims are no longer needed.

pub mod flags;
pub mod go_log;
pub mod log_norm;
pub mod tor_proto;
