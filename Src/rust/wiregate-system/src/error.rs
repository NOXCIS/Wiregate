// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use crate::command::CommandError;

pub type Result<T> = std::result::Result<T, SystemError>;

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("hook rejected: {reason}")]
    HookRejected { reason: String, line: usize },
    #[error("archive error: {0}")]
    Archive(String),
    #[error("process error: {0}")]
    Process(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
