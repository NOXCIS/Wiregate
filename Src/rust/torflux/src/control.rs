// Tor control port client helpers: AUTHENTICATE / SIGNAL NEWNYM / SIGNAL HUP
// / SIGNAL HALT / GETINFO circuit-status.
//
// Mirrors the byte-on-wire behaviour of Src/torflux/torflux.go (same command
// wording and deadline handling) so the log-file contents stay identical.

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::time::Duration;

use crate::tor_proto::{dial, escape_tor_password, write_cmd};

pub const CONTROL_PORT_MAIN: u16 = 9051;
pub const CONTROL_PORT_DNS: u16 = 9054;
pub const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);

fn read_line(reader: &mut BufReader<&mut TcpStream>) -> std::io::Result<String> {
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "EOF",
        ));
    }
    Ok(line)
}

fn authenticate(reader: &mut BufReader<&mut TcpStream>, password: &str) -> Result<(), String> {
    if password.is_empty() {
        return Ok(());
    }
    let auth = format!("AUTHENTICATE \"{}\"", escape_tor_password(password));
    // SAFETY: a BufReader owns a &mut TcpStream, so we reach the underlying
    // stream through `get_mut` to issue the write.
    write_cmd(reader.get_mut(), &auth).map_err(|e| format!("write failed: {e}"))?;
    let resp = read_line(reader).map_err(|e| format!("Failed to read auth response: {e}"))?;
    if !resp.contains("250") {
        return Err("Tor authentication failed".to_string());
    }
    Ok(())
}

/// Send SIGNAL NEWNYM and stream back the current circuit-status block.
/// Returns the raw multi-line status reply on success.
pub fn send_newnym(port: u16, password: &str) -> Result<String, String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT)
        .map_err(|_| "Connection to Tor control port failed".to_string())?;
    let mut reader = BufReader::new(&mut conn);

    authenticate(&mut reader, password)?;

    write_cmd(reader.get_mut(), "SIGNAL NEWNYM")
        .map_err(|e| format!("Failed to send NEWNYM: {e}"))?;
    let resp = read_line(&mut reader)
        .map_err(|e| format!("Failed to read NEWNYM response: {e}"))?;
    if !resp.contains("250") {
        return Err("Failed to send NEWNYM signal".to_string());
    }

    write_cmd(reader.get_mut(), "GETINFO circuit-status")
        .map_err(|e| format!("Failed to write GETINFO: {e}"))?;

    let mut status = String::new();
    loop {
        match read_line(&mut reader) {
            Ok(line) => {
                status.push_str(&line);
                if line.trim_start().starts_with("250 ") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    Ok(status)
}

pub fn send_hup(port: u16, password: &str) -> Result<(), String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT)
        .map_err(|_| "Connection to Tor control port failed".to_string())?;
    let mut reader = BufReader::new(&mut conn);

    authenticate(&mut reader, password)?;
    write_cmd(reader.get_mut(), "SIGNAL HUP")
        .map_err(|e| format!("Failed to write SIGNAL HUP: {e}"))?;
    let resp = read_line(&mut reader)
        .map_err(|e| format!("Failed to read HUP response: {e}"))?;
    if !resp.contains("250") {
        return Err("Failed to send HUP signal".to_string());
    }
    Ok(())
}

pub fn send_halt(port: u16, password: &str) -> Result<(), String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT).map_err(|e| {
        format!("Connection to Tor control port {port} failed: {e}")
    })?;
    let mut reader = BufReader::new(&mut conn);

    authenticate(&mut reader, password)
        .map_err(|e| format!("{e} on port {port}"))?;
    write_cmd(reader.get_mut(), "SIGNAL HALT")
        .map_err(|e| format!("Failed to read HALT response on port {port}: {e}"))?;
    let resp = read_line(&mut reader).map_err(|e| {
        format!("Failed to read HALT response on port {port}: {e}")
    })?;
    if !resp.contains("250") {
        return Err(format!("Failed to send HALT signal to port {port}"));
    }
    Ok(())
}
