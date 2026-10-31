// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Core WireGate domain model: configuration files, peers, keys, IP
//! allocation, validation, and AmneziaWG CPS scrambling.

pub mod config_file;
pub mod cps;
pub mod error;
pub mod ip;
pub mod keys;
pub mod model;
pub mod registry;
pub mod validate;

pub use config_file::{ConfigFile, PeerSection, Protocol, Section};
pub use cps::{
    cps_payload_byte_size, fit_cps_pattern, scramble_cps_pattern, PythonRandom,
    CPS_MAX_PAYLOAD_BYTES,
};
pub use error::{DomainError, Result};
pub use model::{Configuration, Peer, PeerDefaults};
pub use registry::ConfigRegistry;
pub use validate::{
    normalize_cps_format, string_to_bool, validate_cps_format, validate_dns,
    validate_interface_name, validate_ip_list, validate_ip_networks, validate_keepalive,
    validate_mtu, validate_port,
};
