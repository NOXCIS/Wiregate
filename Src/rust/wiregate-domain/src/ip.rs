// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use ipnet::IpNet;

use crate::error::{DomainError, Result};

/// Allocate the next free host address in a /24-style network.
///
/// The server itself is assumed to own `.1`; peer addresses start at `.2`.
/// IPv6 networks allocate `::2`, `::3`, and so on.
pub fn next_available_ip(
    network: &str,
    used: &[String],
    preferred: Option<&str>,
) -> Result<IpAddr> {
    let net = IpNet::from_str(network.trim())
        .map_err(|_| DomainError::Validation(format!("Invalid network {network}")))?;

    let mut used_set = std::collections::HashSet::new();
    for entry in used {
        for part in entry.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Ok(address) = IpAddr::from_str(part) {
                used_set.insert(address);
            } else if let Ok(cidr) = IpNet::from_str(part) {
                used_set.insert(cidr.addr());
            }
        }
    }

    if let Some(preferred) = preferred {
        let preferred = preferred.trim();
        if let Ok(address) = IpAddr::from_str(preferred) {
            if net.contains(&address) && !used_set.contains(&address) {
                return Ok(address);
            }
        } else if let Ok(cidr) = IpNet::from_str(preferred) {
            if net.contains(&cidr.addr()) && !used_set.contains(&cidr.addr()) {
                return Ok(cidr.addr());
            }
        } else {
            return Err(DomainError::Validation(format!(
                "Preferred address {preferred} is not valid"
            )));
        }
    }

    match net {
        IpNet::V4(net) => {
            let network = u32::from(net.network());
            let broadcast = u32::from(net.broadcast());
            let start = network.saturating_add(2);
            let end = broadcast.saturating_sub(1);
            for candidate in start..=end {
                let address = IpAddr::V4(Ipv4Addr::from(candidate));
                if !used_set.contains(&address) {
                    return Ok(address);
                }
            }
        }
        IpNet::V6(net) => {
            let network = u128::from(net.network());
            let broadcast = u128::from(net.broadcast());
            let start = network.saturating_add(2);
            let end = broadcast.saturating_sub(1);
            let mut candidate = start;
            while candidate <= end {
                let address = IpAddr::V6(Ipv6Addr::from(candidate));
                if !used_set.contains(&address) {
                    return Ok(address);
                }
                candidate = candidate.saturating_add(1);
            }
        }
    }

    Err(DomainError::Validation(format!(
        "No available addresses left in {network}"
    )))
}

/// Strip the prefix from a CIDR and return the host address.
pub fn host_address(value: &str) -> Option<IpAddr> {
    let value = value.trim();
    if let Ok(ip) = IpAddr::from_str(value) {
        return Some(ip);
    }
    IpNet::from_str(value).ok().map(|net| net.addr())
}

pub fn cidr_for_host(address: IpAddr, prefix_len: u8) -> String {
    format!("{address}/{prefix_len}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_next_free_v4() {
        let used = vec!["10.0.0.2/32".to_string(), "10.0.0.3/32".to_string()];
        assert_eq!(
            next_available_ip("10.0.0.1/24", &used, None).unwrap(),
            IpAddr::from_str("10.0.0.4").unwrap()
        );
    }

    #[test]
    fn honors_preferred() {
        assert_eq!(
            next_available_ip("10.0.0.1/24", &["10.0.0.2/32".into()], Some("10.0.0.9")).unwrap(),
            IpAddr::from_str("10.0.0.9").unwrap()
        );
    }
}
