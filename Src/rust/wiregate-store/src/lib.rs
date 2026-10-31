// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Database and cache layer for WireGate.
//!
//! The SQLite/PostgreSQL schema is intentionally compatible with the Python
//! dashboard: fixed table names match the Alembic baseline and each
//! configuration owns `<name>`, `<name>_restrict_access`, `<name>_deleted`,
//! `<name>_transfer`, and `<name>_cps_metrics`.

pub mod cache;
pub mod db;
pub mod error;
pub mod peers;
pub mod records;
pub mod schema;

pub use cache::{Cache, CacheConfig, MemoryCache};
pub use db::{Store, StoreConfig};
pub use error::{Result, StoreError};
pub use peers::PeerRepository;
pub use records::{self as tables, TableSpec};
pub use schema::Backend;
