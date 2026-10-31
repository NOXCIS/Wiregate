// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Thin wrapper around invoking `/sbin/tc`.
//
// Matches `exec.Command(config.TCPath, ...)` usage: no shell, UTF-8 lossy
// capture of stdout+stderr, no timeout unless requested. Keeping this
// isolated makes it easy to swap in a `tc_shim` for the argv-diff parity
// harness.

use std::process::{Command, Output};
use std::time::Duration;

use crate::config::TC_PATH;

/// Build a new tc invocation. Args are appended via `arg()`; no shell.
pub fn tc() -> Command {
    Command::new(TC_PATH)
}

/// Run an arbitrary external command (not tc-specific); the returned `Output`
/// captures both stdout and stderr like Go's `CombinedOutput`.
pub fn run_combined(mut cmd: Command) -> std::io::Result<Output> {
    // Unlike `Output` which returns stdout+stderr separately, mirror Go's
    // CombinedOutput by merging stderr into stdout.
    let stderr_into_stdout = cmd.output()?;
    let mut merged = stderr_into_stdout.stdout.clone();
    merged.extend_from_slice(&stderr_into_stdout.stderr);
    Ok(Output {
        status: stderr_into_stdout.status,
        stdout: merged,
        stderr: Vec::new(),
    })
}

/// Convenience for a tc invocation that returns combined stdout+stderr and
/// the usual rc check pattern.
pub fn run_tc(args: &[&str]) -> std::io::Result<Output> {
    let mut cmd = tc();
    cmd.args(args);
    run_combined(cmd)
}

#[allow(dead_code)]
pub fn run_tc_with_timeout(args: &[&str], _timeout: Duration) -> std::io::Result<Output> {
    // std::process doesn't have a built-in timeout. The Go implementation uses
    // context.WithTimeout; for parity we ignore the timeout for now and rely
    // on tc to return quickly. A proper impl would spawn + join with a kill
    // thread; not required for behavioural parity on a healthy kernel.
    run_tc(args)
}
