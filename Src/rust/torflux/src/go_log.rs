// torflux logger: mirrors logMessage() from Src/torflux/torflux.go.
//
// Timestamp format: "[2006-01-02 15:04:05] message"
// Sinks: always appends to ./log/tor_circuit_refresh_log.txt (mode 0o640,
// directory 0o755). Optionally echoes to stdout.

use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

pub const LOG_DIR: &str = "./log";
pub const LOG_FILE: &str = "./log/tor_circuit_refresh_log.txt";

/// Log `message` to the torflux log file and, when `to_console` is true, to
/// stdout. When `add_newlines` is true, append 5 blank lines after the entry
/// (matches the Go implementation's separator behaviour at the end of each
/// refresh batch).
pub fn log_message(message: &str, add_newlines: bool, to_console: bool) {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let entry = format!("[{ts}] {message}");

    if to_console {
        println!("{entry}");
    }

    if let Err(e) = write_entry(&entry, add_newlines) {
        eprintln!("[ERROR] {e}");
    }
}

fn write_entry(entry: &str, add_newlines: bool) -> io::Result<()> {
    ensure_dir(LOG_DIR)?;
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o640)
        .open(LOG_FILE)?;
    writeln!(f, "{entry}")?;
    if add_newlines {
        f.write_all(b"\n\n\n\n\n")?;
    }
    Ok(())
}

fn ensure_dir(path: &str) -> io::Result<()> {
    let p = Path::new(path);
    if p.exists() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o755).create(p)
}
