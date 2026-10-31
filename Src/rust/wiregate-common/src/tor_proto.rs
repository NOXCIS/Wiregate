// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Minimal helpers for talking to the Tor control port.
//
// Mirrors `escapeTorPassword` in Src/torflux/torflux.go and the control-port
// dance in Src/healthcheck/healthcheck.go so we preserve byte-for-byte parity
// with the Go implementation (password escaping and AUTHENTICATE/GETINFO
// wording).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Escape a password for Tor control protocol string quoting.
///
/// Matches the replacer in Src/torflux/torflux.go and
/// Src/healthcheck/healthcheck.go:
///   `\` -> `\\`
///   `"` -> `\"`
///   strip `\r` and `\n`
pub fn escape_tor_password(pw: &str) -> String {
    let mut out = String::with_capacity(pw.len());
    for ch in pw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// Open a TCP connection to `host:port` with a dial timeout; the returned
/// stream has both read and write deadlines set to the same duration, mirroring
/// `conn.SetDeadline(time.Now().Add(socketTimeout))` in the Go implementation.
pub fn dial(host: &str, port: u16, timeout: Duration) -> std::io::Result<TcpStream> {
    let mut last_err = std::io::Error::other("no addresses resolved");
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(timeout))?;
                return Ok(stream);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Read up to `cap` bytes from the stream into a String (replacing invalid
/// UTF-8 with replacement chars). Used for short Tor control replies where we
/// only care whether `250` appears.
pub fn read_reply(stream: &mut TcpStream, cap: usize) -> std::io::Result<String> {
    let mut buf = vec![0u8; cap];
    let n = stream.read(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// Write a control command (appends CRLF).
pub fn write_cmd(stream: &mut TcpStream, cmd: &str) -> std::io::Result<()> {
    stream.write_all(cmd.as_bytes())?;
    stream.write_all(b"\r\n")?;
    stream.flush()
}

/// Read a Tor control reply, returning every line up to and including the
/// terminator (a status line whose 4th character is a space, e.g. `250 OK`).
/// Lines beginning with `<status>-` (e.g. `250-AUTH ...`) are continuations
/// and do not terminate the reply.
///
/// This is the standard "Reply Format" from the Tor control-spec; reused for
/// both PROTOCOLINFO and AUTHENTICATE responses.
pub fn read_reply_lines<R: BufRead>(reader: &mut R) -> std::io::Result<String> {
    let mut out = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Tor control connection closed before reply terminator",
            ));
        }
        out.push_str(&line);
        // Per Tor spec the 4th byte distinguishes continuation (`-`) and
        // mid-reply data (`+`) from the final status line (` `).
        if let Some(c) = line.as_bytes().get(3) {
            if *c == b' ' {
                break;
            }
        }
    }
    Ok(out)
}

/// Extract `COOKIEFILE="..."` from a PROTOCOLINFO reply. Returns the path on
/// success. The cookie file path is reported by Tor itself, so we never have
/// to hard-code it on the client side.
pub fn parse_cookiefile(reply: &str) -> Option<String> {
    const KEY: &str = "COOKIEFILE=\"";
    for line in reply.lines() {
        if let Some(start) = line.find(KEY) {
            let s = &line[start + KEY.len()..];
            if let Some(end) = s.find('"') {
                return Some(s[..end].to_string());
            }
        }
    }
    None
}

/// Authenticate to the Tor control port using the COOKIE method.
///
/// We avoid SAFECOOKIE (challenge/response) because torflux/healthcheck and
/// the Tor process both run as the `tor` user inside the container, so the
/// cookie file is owned by us; the simpler COOKIE flow is sufficient and
/// keeps the wire protocol identical to what stem produces for vanguards.
///
/// Caller must own a `BufReader` wrapping the same TcpStream so reply
/// buffering is consistent across PROTOCOLINFO and AUTHENTICATE.
pub fn cookie_authenticate(reader: &mut BufReader<&mut TcpStream>) -> Result<(), String> {
    write_cmd(reader.get_mut(), "PROTOCOLINFO 1")
        .map_err(|e| format!("PROTOCOLINFO write failed: {e}"))?;
    let proto_reply =
        read_reply_lines(reader).map_err(|e| format!("PROTOCOLINFO read failed: {e}"))?;
    if !proto_reply
        .lines()
        .any(|l| l.trim_start().starts_with("250"))
    {
        return Err("PROTOCOLINFO failed".to_string());
    }
    let cookie_path = parse_cookiefile(&proto_reply).ok_or_else(|| {
        "PROTOCOLINFO did not return COOKIEFILE (CookieAuthentication not enabled in torrc?)"
            .to_string()
    })?;

    let cookie = fs::read(&cookie_path)
        .map_err(|e| format!("Failed to read cookie file {cookie_path}: {e}"))?;
    // Tor's COOKIE method expects the raw 32-byte cookie hex-encoded with no
    // surrounding quotes. We encode without an external `hex` crate to keep
    // this binary's dependency footprint minimal.
    let mut hex = String::with_capacity(cookie.len() * 2);
    for b in &cookie {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }

    write_cmd(reader.get_mut(), &format!("AUTHENTICATE {hex}"))
        .map_err(|e| format!("AUTHENTICATE write failed: {e}"))?;
    let auth_reply =
        read_reply_lines(reader).map_err(|e| format!("AUTHENTICATE read failed: {e}"))?;
    if !auth_reply
        .lines()
        .any(|l| l.trim_start().starts_with("250"))
    {
        return Err("Tor cookie authentication failed".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_password_handles_backslash_and_quote() {
        assert_eq!(escape_tor_password(r#"pass"word\x"#), r#"pass\"word\\x"#);
    }

    #[test]
    fn escape_password_strips_newlines() {
        assert_eq!(escape_tor_password("ab\r\ncd"), "abcd");
    }

    #[test]
    fn escape_password_empty() {
        assert_eq!(escape_tor_password(""), "");
    }

    #[test]
    fn escape_password_plain_passthrough() {
        assert_eq!(escape_tor_password("plain-text-123"), "plain-text-123");
    }

    #[test]
    fn parse_cookiefile_extracts_path() {
        let reply = "250-PROTOCOLINFO 1\r\n\
                     250-AUTH METHODS=COOKIE,SAFECOOKIE,HASHEDPASSWORD COOKIEFILE=\"/var/lib/tor/control_auth_cookie\"\r\n\
                     250-VERSION Tor=\"0.4.8.10\"\r\n\
                     250 OK\r\n";
        assert_eq!(
            parse_cookiefile(reply).as_deref(),
            Some("/var/lib/tor/control_auth_cookie")
        );
    }

    #[test]
    fn parse_cookiefile_returns_none_when_password_only() {
        let reply = "250-PROTOCOLINFO 1\r\n\
                     250-AUTH METHODS=HASHEDPASSWORD\r\n\
                     250-VERSION Tor=\"0.4.8.10\"\r\n\
                     250 OK\r\n";
        assert_eq!(parse_cookiefile(reply), None);
    }

    #[test]
    fn read_reply_lines_stops_at_terminator() {
        use std::io::Cursor;
        let raw = "250-PROTOCOLINFO 1\r\n250-AUTH METHODS=COOKIE\r\n250 OK\r\nshould-not-be-read";
        let mut reader = Cursor::new(raw.as_bytes());
        let reply = read_reply_lines(&mut reader).expect("reply parses");
        assert!(reply.contains("PROTOCOLINFO 1"));
        assert!(reply.contains("AUTH METHODS=COOKIE"));
        assert!(reply.contains("250 OK"));
        assert!(!reply.contains("should-not-be-read"));
    }
}
