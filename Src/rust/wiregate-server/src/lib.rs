// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! WireGate server: TLS bootstrap, SPA/static serving, and background workers.

pub mod site;
pub mod tasks;
pub mod tls;

pub use site::SiteConfig;
pub use tasks::{spawn_background_tasks, BackgroundTasks};
