// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DomainError {
    #[error("{0}")]
    Validation(String),
    #[error("configuration file not found: {0}")]
    ConfigNotFound(PathBuf),
    #[error("invalid configuration file: {0}")]
    InvalidConfig(String),
    #[error("duplicate configuration {field}: {value}")]
    Duplicate { field: String, value: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid key material: {0}")]
    InvalidKey(String),
}

pub type Result<T> = std::result::Result<T, DomainError>;
