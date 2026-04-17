#![allow(dead_code)] // shared module: each binary uses a subset of the API

// Minimal helpers for talking to the Tor control port.
//
// Mirrors `escapeTorPassword` in Src/torflux/torflux.go and the control-port
// dance in Src/healthcheck/healthcheck.go so we preserve byte-for-byte parity
// with the Go implementation (password escaping and AUTHENTICATE/GETINFO
// wording).

use std::io::{Read, Write};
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
    let mut last_err = std::io::Error::new(std::io::ErrorKind::Other, "no addresses resolved");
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
}
