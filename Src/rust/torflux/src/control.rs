// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Tor control port client helpers: AUTHENTICATE (cookie) / SIGNAL NEWNYM /
// SIGNAL HUP / SIGNAL HALT / GETINFO circuit-status.
//
// Uses Tor's CookieAuthentication (configured by wiregate.sh in
// make_torrc / make_dns_torrc) so the cleartext control-port password no
// longer has to traverse argv or env. Both this binary and the Tor process
// run as the `tor` user inside the container, so the cookie file is owned
// by us and we can authenticate without prompting for a password.

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::time::Duration;

use wiregate_common::tor_proto::{cookie_authenticate, dial, write_cmd};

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

/// Send SIGNAL NEWNYM and stream back the current circuit-status block.
/// Returns the raw multi-line status reply on success.
pub fn send_newnym(port: u16) -> Result<String, String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT)
        .map_err(|_| "Connection to Tor control port failed".to_string())?;
    let mut reader = BufReader::new(&mut conn);

    cookie_authenticate(&mut reader)?;

    write_cmd(reader.get_mut(), "SIGNAL NEWNYM")
        .map_err(|e| format!("Failed to send NEWNYM: {e}"))?;
    let resp =
        read_line(&mut reader).map_err(|e| format!("Failed to read NEWNYM response: {e}"))?;
    if !resp.trim_start().starts_with("250") {
        return Err("Failed to send NEWNYM signal".to_string());
    }

    write_cmd(reader.get_mut(), "GETINFO circuit-status")
        .map_err(|e| format!("Failed to write GETINFO: {e}"))?;

    let mut status = String::new();
    while let Ok(line) = read_line(&mut reader) {
        status.push_str(&line);
        if line.trim_start().starts_with("250 ") {
            break;
        }
    }
    Ok(status)
}

pub fn send_hup(port: u16) -> Result<(), String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT)
        .map_err(|_| "Connection to Tor control port failed".to_string())?;
    let mut reader = BufReader::new(&mut conn);

    cookie_authenticate(&mut reader)?;
    write_cmd(reader.get_mut(), "SIGNAL HUP")
        .map_err(|e| format!("Failed to write SIGNAL HUP: {e}"))?;
    let resp = read_line(&mut reader).map_err(|e| format!("Failed to read HUP response: {e}"))?;
    if !resp.trim_start().starts_with("250") {
        return Err("Failed to send HUP signal".to_string());
    }
    Ok(())
}

pub fn send_halt(port: u16) -> Result<(), String> {
    let mut conn = dial("127.0.0.1", port, SOCKET_TIMEOUT)
        .map_err(|e| format!("Connection to Tor control port {port} failed: {e}"))?;
    let mut reader = BufReader::new(&mut conn);

    cookie_authenticate(&mut reader).map_err(|e| format!("{e} on port {port}"))?;
    write_cmd(reader.get_mut(), "SIGNAL HALT")
        .map_err(|e| format!("Failed to read HALT response on port {port}: {e}"))?;
    let resp = read_line(&mut reader)
        .map_err(|e| format!("Failed to read HALT response on port {port}: {e}"))?;
    if !resp.trim_start().starts_with("250") {
        return Err(format!("Failed to send HALT signal to port {port}"));
    }
    Ok(())
}
