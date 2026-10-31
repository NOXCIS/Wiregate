// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// traffic-weir library surface. Exposes modules to integration tests.

pub mod config;
pub mod peer_ops;
// flags lives in the shared wiregate-common crate; re-exported here so the
// binary and integration tests can keep referring to `traffic_weir::flags`.
pub use wiregate_common::flags;
pub mod go_log;
pub mod ifb;
pub mod qdisc;
pub mod scheduler;
pub mod tc;
pub mod validators;
