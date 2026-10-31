// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// traffic-weir logger: matches Go's `log.New(MultiWriter(stdout,file), "",
// Ldate|Ltime|Lmicroseconds)` output format exactly.
//
//   2006/01/02 15:04:05.000000 message
//
// File mode is 0o640 (matches Src/traffic_weir/logger/logger.go). Writes are
// mutex-serialised so interleaved Printf-from-threads do not shear a line.
//
// The timestamp formatting is delegated to `wiregate_common::go_log::format_line`
// so both torflux and traffic-weir parsers share one golden-testable source of
// truth. This file keeps the crate-specific plumbing (global Logger singleton,
// file path from `crate::config`, and the `logf!` macro) that cannot live in
// a generic library crate.

use wiregate_common::go_log::format_line;

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Mutex, OnceLock};

use crate::config;

struct Logger {
    file: Option<std::fs::File>,
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

pub fn init() -> io::Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o640)
        .open(config::LOG_FILE)?;
    LOGGER
        .set(Mutex::new(Logger { file: Some(file) }))
        .map_err(|_| io::Error::other("logger already initialised"))?;
    Ok(())
}

pub fn log_line(msg: &str) {
    let line = format_line(msg);

    let _ = io::stdout().write_all(line.as_bytes());

    if let Some(guarded) = LOGGER.get() {
        if let Ok(mut g) = guarded.lock() {
            if let Some(f) = g.file.as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}

#[macro_export]
macro_rules! logf {
    ($($arg:tt)*) => {
        $crate::go_log::log_line(&format!($($arg)*))
    };
}
