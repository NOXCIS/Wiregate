// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// Input validators for traffic-weir, newtyped so that every tc argv path is
// compile-time guaranteed to receive a pre-validated value.
//
// Rules and error messages mirror Src/traffic_weir/main.go lines 19-68
// (validateInterface, validatePeerKey, validateAllowedIPs) byte-for-byte so
// existing callers that assert on stderr text keep working.

use std::fmt;
use std::net::IpAddr;

#[derive(Debug, Clone)]
pub struct InterfaceName(String);

impl InterfaceName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for InterfaceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for InterfaceName {
    type Error = String;

    fn try_from(name: &str) -> Result<Self, Self::Error> {
        // Regex: ^[a-zA-Z][a-zA-Z0-9_-]{0,14}$
        let bytes = name.as_bytes();
        let valid = (1..=15).contains(&bytes.len())
            && bytes[0].is_ascii_alphabetic()
            && bytes[1..]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
        if !valid {
            return Err(format!(
                "invalid interface name \"{name}\": must be 1-15 alphanumeric/dash/underscore chars starting with a letter"
            ));
        }
        Ok(InterfaceName(name.to_string()))
    }
}

#[derive(Debug, Clone)]
pub struct PeerId(String);

impl PeerId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for PeerId {
    type Error = String;

    fn try_from(peer: &str) -> Result<Self, Self::Error> {
        if peer.is_empty() {
            return Err("peer id must not be empty".to_string());
        }
        if peer.len() > 128 {
            return Err("peer id too long (max 128 characters)".to_string());
        }
        const DISALLOWED: &[&str] = &[
            "..", ";", "|", "\n", "\r", "\t", " ", "`", "$", "(", ")", "<", ">", "&", "\\",
        ];
        for bad in DISALLOWED {
            if peer.contains(bad) {
                return Err(
                    "invalid peer id: disallowed characters or path-like sequences".to_string(),
                );
            }
        }
        for c in peer.chars() {
            let ok = c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=');
            if !ok {
                return Err(format!("invalid peer id: invalid character '{c}'"));
            }
        }
        Ok(PeerId(peer.to_string()))
    }
}

/// A validated allowed-IP entry. Accepts either a bare IP or CIDR form,
/// matching Go `validateAllowedIPs`.
#[derive(Debug, Clone)]
pub struct AllowedIp {
    raw: String,
    ip: IpAddr,
}

impl AllowedIp {
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    pub fn is_v6(&self) -> bool {
        self.ip.is_ipv6()
    }

    /// Bare IP (strip the CIDR suffix if present). Used by tc filter rules.
    pub fn ip_only(&self) -> String {
        self.ip.to_string()
    }

    /// Fully-masked form: `/32` for IPv4 or `/128` for IPv6.
    pub fn host_cidr(&self) -> String {
        if self.ip.is_ipv6() {
            format!("{}/128", self.ip)
        } else {
            format!("{}/32", self.ip)
        }
    }
}

impl fmt::Display for AllowedIp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl TryFrom<&str> for AllowedIp {
    type Error = String;

    fn try_from(ip: &str) -> Result<Self, Self::Error> {
        let ip = ip.trim();
        if ip.is_empty() {
            return Err("invalid IP address \"\"".to_string());
        }
        if let Some((host, mask)) = ip.split_once('/') {
            let addr: IpAddr = host
                .parse()
                .map_err(|e| format!("invalid CIDR \"{ip}\": {e}"))?;
            let mask: u8 = mask
                .parse()
                .map_err(|e| format!("invalid CIDR \"{ip}\": {e}"))?;
            let max_mask = if addr.is_ipv6() { 128 } else { 32 };
            if mask > max_mask {
                return Err(format!("invalid CIDR \"{ip}\": prefix length out of range"));
            }
            Ok(AllowedIp {
                raw: ip.to_string(),
                ip: addr,
            })
        } else {
            let addr: IpAddr = ip
                .parse()
                .map_err(|_| format!("invalid IP address \"{ip}\""))?;
            Ok(AllowedIp {
                raw: ip.to_string(),
                ip: addr,
            })
        }
    }
}

pub fn parse_allowed_ips(raw: &str) -> Result<Vec<AllowedIp>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(AllowedIp::try_from)
        .collect()
}

pub fn validate_scheduler(kind: &str) -> Result<String, String> {
    match kind {
        "htb" | "hfsc" => Ok(kind.to_string()),
        other => Err(format!(
            "Invalid scheduler type \"{other}\". Must be one of: htb, hfsc"
        )),
    }
}

pub fn validate_protocol(proto: &str) -> Result<(), String> {
    if proto == "wg" || proto == "awg" {
        Ok(())
    } else {
        Err(format!(
            "Invalid protocol {proto}. Must be either 'wg' or 'awg'"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_names() {
        assert!(InterfaceName::try_from("wg0").is_ok());
        assert!(InterfaceName::try_from("lo").is_ok());
        assert!(InterfaceName::try_from("eth0").is_ok());
        assert!(InterfaceName::try_from("").is_err());
        assert!(InterfaceName::try_from("0wg").is_err());
        assert!(InterfaceName::try_from("wg;rm").is_err());
        assert!(InterfaceName::try_from("a".repeat(16).as_str()).is_err());
        assert!(InterfaceName::try_from("a".repeat(15).as_str()).is_ok());
    }

    #[test]
    fn peer_ids() {
        assert!(PeerId::try_from("test_peer").is_ok());
        assert!(PeerId::try_from("ABCdef/1+2=").is_ok());
        assert!(PeerId::try_from("").is_err());
        assert!(PeerId::try_from("test;rm -rf /").is_err());
        assert!(PeerId::try_from("../etc/passwd").is_err());
        assert!(PeerId::try_from("test|cat /etc/passwd").is_err());
        assert!(PeerId::try_from("`whoami`").is_err());
        assert!(PeerId::try_from("a".repeat(129).as_str()).is_err());
    }

    #[test]
    fn allowed_ips_cidr() {
        let ip = AllowedIp::try_from("10.0.0.1/32").unwrap();
        assert_eq!(ip.ip_only(), "10.0.0.1");
        assert_eq!(ip.host_cidr(), "10.0.0.1/32");
        assert!(!ip.is_v6());

        let ip = AllowedIp::try_from("::1/128").unwrap();
        assert!(ip.is_v6());
        assert_eq!(ip.host_cidr(), "::1/128");

        let ip = AllowedIp::try_from("fe80::1").unwrap();
        assert!(ip.is_v6());
    }

    #[test]
    fn allowed_ips_rejects_bogus() {
        assert!(AllowedIp::try_from("not-an-ip").is_err());
        assert!(AllowedIp::try_from("10.0.0.1/99").is_err());
        assert!(AllowedIp::try_from("10.0.0.1/foo").is_err());
        assert!(AllowedIp::try_from("").is_err());
    }

    #[test]
    fn parse_allowed_ips_trims_and_skips_blanks() {
        let parsed = parse_allowed_ips("10.0.0.1/32, 10.0.0.2/32 ,").unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].ip_only(), "10.0.0.1");
        assert_eq!(parsed[1].ip_only(), "10.0.0.2");
    }

    #[test]
    fn scheduler_and_protocol_validators() {
        assert!(validate_scheduler("htb").is_ok());
        assert!(validate_scheduler("hfsc").is_ok());
        assert!(validate_scheduler("cake").is_err());
        assert!(validate_scheduler("").is_err());
        assert!(validate_protocol("wg").is_ok());
        assert!(validate_protocol("awg").is_ok());
        assert!(validate_protocol("tcp").is_err());
    }
}
