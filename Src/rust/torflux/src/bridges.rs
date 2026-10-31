// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

// BridgeDB fetch + parse, matching `fetchBridges` in Src/torflux/torflux.go.
//
// The regex and HTML-entity replacement are preserved so the stdout line
// format is identical to the Go binary; the Python dashboard parses this
// output directly.

use regex::Regex;
use std::time::Duration;
use ureq::config::IpFamily;

pub const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const BRIDGEDB_URL: &str = "https://bridges.torproject.org/bridges";

pub fn fetch_bridges(transport: &str) -> Result<String, String> {
    let url = format!("{BRIDGEDB_URL}?transport={transport}");

    // First attempt uses the OS-default address selection (AAAA over A per
    // RFC 6724) which is the right behaviour on dual-stack hosts where IPv6
    // is actually routable. ureq 3 does not implement Happy Eyeballs
    // (RFC 8305) and bails on the first ENETUNREACH/EHOSTUNREACH instead of
    // failing over to IPv4 — see ureq #535/#718. In container setups whose
    // IPv6 default gateway is fake (e.g. compose using the RFC 3849 doc
    // prefix 2001:db8::/32) this leaves the request stuck on the broken
    // family. The Ipv4Only retry below restores connectivity in that case
    // without harming pure-IPv4 or working dual-stack environments.
    let body = match try_fetch(&url, IpFamily::Any) {
        Ok(b) => b,
        Err(e) if is_network_unreachable(&e) => try_fetch(&url, IpFamily::Ipv4Only)
            .map_err(|e2| format!("failed to fetch bridges: {e}; ipv4 fallback: {e2}"))?,
        Err(e) => return Err(format!("failed to fetch bridges: {e}")),
    };

    parse_bridges(&body, transport)
}

fn try_fetch(url: &str, family: IpFamily) -> Result<String, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .ip_family(family)
        .build()
        .new_agent();

    let resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("received status code {status}"));
    }
    resp.into_body()
        .read_to_string()
        .map_err(|e| format!("failed to read response: {e}"))
}

/// Detect kernel-level "no route" errors that mean a different address
/// family might still succeed. We match by substring because ureq wraps
/// `std::io::Error` and the textual form is the only stable contract we
/// have across ureq versions.
fn is_network_unreachable(e: &str) -> bool {
    let s = e.to_ascii_lowercase();
    s.contains("network unreachable")
        || s.contains("host unreachable")
        || s.contains("no route to host")
        || s.contains("os error 101") // ENETUNREACH
        || s.contains("os error 113") // EHOSTUNREACH
        || s.contains("address family not supported")
}

/// Extract bridge lines from a BridgeDB HTML response. Exposed so tests can
/// feed captured fixtures without hitting the network.
pub fn parse_bridges(body: &str, transport: &str) -> Result<String, String> {
    let pattern = match transport {
        "obfs4" => r"(obfs4\s+[^<]+)<br/?>",
        "webtunnel" => r"(webtunnel\s+[^<]+)<br/?>",
        _ => return Err(format!("unsupported transport type: {transport}")),
    };

    let re = Regex::new(pattern).expect("static regex compiles");
    let mut out = String::new();
    let mut count = 0;
    for caps in re.captures_iter(body) {
        if let Some(m) = caps.get(1) {
            let bridge = m.as_str().trim();
            let bridge = bridge.replace("&#43;", "+");
            out.push_str(&bridge);
            out.push('\n');
            count += 1;
        }
    }

    if count == 0 {
        return Err("no bridges found in response".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_transport() {
        let err = parse_bridges("anything", "meek").unwrap_err();
        assert!(err.contains("unsupported transport type"));
    }

    #[test]
    fn extracts_obfs4_lines() {
        let body = "<p>obfs4 192.0.2.1:443 CAFE cert=xyz iat-mode=0<br/>obfs4 198.51.100.2:8080 BEEF cert=abc iat-mode=1<br/></p>";
        let out = parse_bridges(body, "obfs4").unwrap();
        assert_eq!(
            out,
            "obfs4 192.0.2.1:443 CAFE cert=xyz iat-mode=0\nobfs4 198.51.100.2:8080 BEEF cert=abc iat-mode=1\n"
        );
    }

    #[test]
    fn html_entity_plus_replaced() {
        let body = "<p>obfs4 192.0.2.1:443 CAFE cert=a&#43;b iat-mode=0<br/></p>";
        let out = parse_bridges(body, "obfs4").unwrap();
        assert_eq!(out, "obfs4 192.0.2.1:443 CAFE cert=a+b iat-mode=0\n");
    }

    #[test]
    fn extracts_webtunnel_lines() {
        let body =
            "<p>webtunnel [2001:db8::1]:443 CAFE url=https://example.com/xyz ver=0.0.1<br></p>";
        let out = parse_bridges(body, "webtunnel").unwrap();
        assert_eq!(
            out,
            "webtunnel [2001:db8::1]:443 CAFE url=https://example.com/xyz ver=0.0.1\n"
        );
    }

    #[test]
    fn no_matches_is_error() {
        let err = parse_bridges("<p>nothing here</p>", "obfs4").unwrap_err();
        assert!(err.contains("no bridges found"));
    }

    #[test]
    fn classifies_unreachable_errors() {
        assert!(is_network_unreachable(
            "io: Network unreachable (os error 101)"
        ));
        assert!(is_network_unreachable(
            "io: No route to host (os error 113)"
        ));
        assert!(is_network_unreachable(
            "Connect failed: address family not supported"
        ));
        assert!(!is_network_unreachable("Connection refused (os error 111)"));
        assert!(!is_network_unreachable("io: Connection reset by peer"));
    }
}
