// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::net::IpAddr;
use std::str::FromStr;
use std::sync::LazyLock;

use ipnet::IpNet;
use regex::Regex;

use crate::cps::{fit_cps_pattern, CPS_MAX_PAYLOAD_BYTES};
use crate::error::{DomainError, Result};

// Python's configuration validator accepted names up to the Linux IFNAMSIZ
// boundary inclusive of the trailing NUL (i.e. 16 visible characters, which the
// canonical recovery suite relies on). Keep the same accepted set; names that
// are brought up as interfaces are still bounded by wg-quick itself.
static INTERFACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9_-]{0,15}$").expect("valid regex"));
static DNS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z]{0,61}$")
        .expect("valid regex")
});
static CPS_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(<b\s+0x[0-9a-fA-F]+>|<c>|<t>|<r\s+\d+>|<rc\s+\d+>|<rd\s+\d+>)+$")
        .expect("valid regex")
});
static CPS_LENGTH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(?:r|rc|rd)\s+(\d+)>").expect("valid regex"));
static UNSAFE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[;|&`$<>\n\r]").expect("valid regex"));
static HEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]+$").expect("valid regex"));

pub fn validate_interface_name(name: &str) -> Result<()> {
    if !INTERFACE_RE.is_match(name) {
        return Err(DomainError::Validation(
            "Configuration name must start with a letter and contain only letters, digits, '_' or '-' (max 16 chars)"
                .into(),
        ));
    }
    Ok(())
}

pub fn validate_port(port: &str) -> Result<u16> {
    let parsed: u16 = port
        .trim()
        .parse()
        .map_err(|_| DomainError::Validation("Listen port must be a number".into()))?;
    if parsed == 0 {
        return Err(DomainError::Validation(
            "Listen port must be between 1 and 65535".into(),
        ));
    }
    Ok(parsed)
}

fn parse_network(value: &str) -> Option<IpNet> {
    if let Ok(net) = IpNet::from_str(value) {
        return Some(net);
    }
    if let Ok(ip) = IpAddr::from_str(value) {
        return match ip {
            IpAddr::V4(ip) => Some(IpNet::from_str(&format!("{ip}/32")).ok()?),
            IpAddr::V6(ip) => Some(IpNet::from_str(&format!("{ip}/128")).ok()?),
        };
    }
    None
}

pub fn validate_ip_networks(value: &str) -> Result<()> {
    if UNSAFE_RE.is_match(value) {
        return Err(DomainError::Validation(
            "Allowed IPs contain unsafe characters".into(),
        ));
    }
    for part in value.replace(' ', "").split(',') {
        if part.is_empty() {
            return Err(DomainError::Validation(
                "Allowed IPs must be a comma-separated list".into(),
            ));
        }
        if parse_network(part).is_none() {
            return Err(DomainError::Validation(format!(
                "{part} is not a valid IP address or CIDR range"
            )));
        }
    }
    Ok(())
}

pub fn validate_ip_list(value: &str) -> Result<()> {
    for part in value.replace(' ', "").split(',') {
        if part.is_empty() || IpAddr::from_str(part).is_err() {
            return Err(DomainError::Validation(format!(
                "{part} is not a valid IP address"
            )));
        }
    }
    Ok(())
}

pub fn validate_dns(value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Ok(());
    }
    for address in value.replace(' ', "").split(',') {
        if address.is_empty() {
            return Err(DomainError::Validation(
                "DNS contains an empty entry".into(),
            ));
        }
        if IpAddr::from_str(address).is_ok() || DNS_RE.is_match(address) {
            continue;
        }
        return Err(DomainError::Validation(format!(
            "{address} does not appear to be a valid DNS address"
        )));
    }
    Ok(())
}

pub fn validate_mtu(mtu: i32) -> Result<()> {
    if !(0..=1460).contains(&mtu) {
        return Err(DomainError::Validation(
            "MTU must be between 0 and 1460".into(),
        ));
    }
    Ok(())
}

pub fn validate_keepalive(keepalive: i32) -> Result<()> {
    if !(0..=65535).contains(&keepalive) {
        return Err(DomainError::Validation(
            "Persistent keepalive must be between 0 and 65535".into(),
        ));
    }
    Ok(())
}

pub fn string_to_bool(value: &str) -> bool {
    matches!(
        value.trim().replace(' ', "").to_lowercase().as_str(),
        "yes" | "true" | "t" | "1" | "on"
    )
}

pub fn normalize_cps_format(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.contains('<') && value.contains('>') {
        return fit_cps_pattern(value, CPS_MAX_PAYLOAD_BYTES);
    }
    if let Some(hex) = value.strip_prefix("0x") {
        if HEX_RE.is_match(hex) {
            return fit_cps_pattern(&format!("<b 0x{hex}>"), CPS_MAX_PAYLOAD_BYTES);
        }
    }
    value.to_string()
}

pub fn validate_cps_format(value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Ok(());
    }
    let normalized = normalize_cps_format(value);
    if !CPS_TAG_RE.is_match(&normalized) {
        return Err(DomainError::Validation(
            "Invalid CPS format. Expected tags like <b 0xHEX>, <c>, <t>, <r LENGTH>, <rc LENGTH>, <rd LENGTH>".into(),
        ));
    }
    for capture in CPS_LENGTH_RE.captures_iter(&normalized) {
        let length: u32 = capture[1]
            .parse()
            .map_err(|_| DomainError::Validation("Invalid CPS length".into()))?;
        if length == 0 || length > 1000 {
            return Err(DomainError::Validation(format!(
                "Random length {length} must be between 1 and 1000"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_rules() {
        assert!(validate_interface_name("wg0").is_ok());
        assert!(validate_interface_name("awg-test_1").is_ok());
        assert!(validate_interface_name("1bad").is_err());
        assert!(validate_interface_name("toolonginterfacename").is_err());
    }

    #[test]
    fn ip_rules() {
        assert!(validate_ip_networks("10.0.0.1/24, 2001:db8::1/64").is_ok());
        assert!(validate_ip_networks("10.0.0.1").is_ok());
        assert!(validate_ip_networks("nope").is_err());
        assert!(validate_ip_networks("10.0.0.1/24;rm -rf /").is_err());
    }

    #[test]
    fn cps_rules() {
        assert!(validate_cps_format("<b 0x474554><c><r 16>").is_ok());
        assert!(validate_cps_format("0x474554").is_ok());
        assert!(validate_cps_format("<b 0xZZ>").is_err());
        assert!(validate_cps_format("<r 1001>").is_err());
    }
}
