# WireGate Tor Integration Guide

WireGate includes comprehensive Tor integration for enhanced privacy and censorship circumvention. This guide covers configuration, transport plugins, and best practices.

## Table of Contents

- [Overview](#overview)
- [Quick Start](#quick-start)
- [Transport Plugins](#transport-plugins)
- [Bridge Configuration](#bridge-configuration)
- [Exit Node Selection](#exit-node-selection)
- [Tor Vanguards](#tor-vanguards)
- [DNS Over Tor](#dns-over-tor)
- [Circuit Rotation](#circuit-rotation)
- [Dashboard Controls](#dashboard-controls)
- [Troubleshooting](#troubleshooting)
- [Security Considerations](#security-considerations)

---

## Overview

WireGate's Tor integration provides:

- **Exit Proxy**: Route VPN traffic through the Tor network
- **Pluggable Transports**: Bypass censorship with Snowflake, WebTunnel, or Obfs4
- **Bridge Support**: Connect through Tor bridges for additional obfuscation
- **Vanguards**: Guard-node protection is not bundled in 3.0 (see [Tor Vanguards](#tor-vanguards))
- **Automatic Circuit Rotation**: Periodic new Tor circuits for privacy

### Architecture

```
WireGuard Peer → WireGate → Tor SOCKS Proxy → Tor Network → Exit Node → Internet
```

When Tor is enabled, traffic from WireGuard peers is routed through Tor's TransPort feature, providing anonymity without requiring SOCKS proxy configuration on clients.

---

## Quick Start

### Enable Tor with Default Settings

```yaml
services:
  wiregate:
    environment:
      - WGD_TOR_PROXY=true
```

### Enable Tor with Bridges (Recommended for Censored Networks)

```yaml
services:
  wiregate:
    environment:
      - WGD_TOR_PROXY=true
      - WGD_TOR_BRIDGES=true
      - WGD_TOR_PLUGIN=snowflake
```

### Enable Tor with Exit Node Selection

```yaml
services:
  wiregate:
    environment:
      - WGD_TOR_PROXY=true
      - WGD_TOR_EXIT_NODES={ch},{de},{nl}
      - WGD_TOR_DNS_EXIT_NODES={ch}
```

---

## Transport Plugins

WireGate includes pre-compiled binaries for three pluggable transports.

### Snowflake

Best for: General censorship circumvention

```yaml
environment:
  - WGD_TOR_PLUGIN=snowflake
```

**How it works**: Uses WebRTC to connect through volunteer-run proxies. Traffic appears as video conferencing.

**Pros**:
- Widely available
- Difficult to block
- Low latency compared to other transports

**Cons**:
- Dependent on volunteer proxies
- May be slower during high-demand periods

### WebTunnel

Best for: Networks that allow HTTPS but block Tor

```yaml
environment:
  - WGD_TOR_PLUGIN=webtunnel
```

**How it works**: Tunnels Tor traffic through HTTPS connections, appearing as normal web traffic.

**Pros**:
- Looks like regular HTTPS traffic
- Works on most networks
- Good performance

**Cons**:
- Requires specific bridge configuration
- Limited bridge availability

### Obfs4

Best for: Maximum obfuscation

```yaml
environment:
  - WGD_TOR_PLUGIN=obfs4
```

**How it works**: Transforms Tor traffic to look like random data, making it unrecognizable.

**Pros**:
- Strong obfuscation
- Well-tested and mature

**Cons**:
- Higher latency
- May experience connection drops
- Easier to fingerprint than newer transports

> **Note**: Obfs4 may have higher latency and connection instability. Use Snowflake or WebTunnel when possible.

---

## Bridge Configuration

Bridges are unlisted Tor relays that help bypass censorship.

### Enable Bridges

```yaml
environment:
  - WGD_TOR_BRIDGES=true
  - WGD_TOR_PLUGIN=snowflake  # or webtunnel, obfs4
```

### Bridge Behavior

When `WGD_TOR_BRIDGES=true`:
- WireGate automatically obtains bridges from Tor Project
- Bridges are refreshed periodically
- Connection attempts use bridge relays instead of public directory

### Bridge Refresh

Bridges can be refreshed through the dashboard:
1. Navigate to Tor settings
2. Click "Refresh Bridges"
3. Wait for new bridge lines to be obtained

---

## Exit Node Selection

Control which countries your traffic exits through.

### Exit Node Countries

```yaml
environment:
  - WGD_TOR_EXIT_NODES={ch},{de},{nl},{is}
```

### DNS Exit Node Countries

Separate setting for DNS queries:

```yaml
environment:
  - WGD_TOR_DNS_EXIT_NODES={ch}
```

### Country Code Format

- Use curly braces: `{us}`
- Separate multiple countries with commas: `{us},{ch},{de}`
- No spaces between codes

### Common Country Codes

| Code | Country |
|------|---------|
| `{us}` | United States |
| `{gb}` | United Kingdom |
| `{de}` | Germany |
| `{ch}` | Switzerland |
| `{nl}` | Netherlands |
| `{is}` | Iceland |
| `{se}` | Sweden |
| `{no}` | Norway |
| `{ca}` | Canada |
| `{au}` | Australia |

For the complete list, see [Tor Country Codes](https://sccmrookie.blogspot.com/2016/03/tor-country-codes-list.html).

### Privacy-Focused Countries

For maximum privacy, consider exit nodes in countries with strong privacy laws:
- Switzerland (`{ch}`)
- Iceland (`{is}`)
- Netherlands (`{nl}`)
- Sweden (`{se}`)

---

## Tor Vanguards

> **WireGate 3.0 limitation:** the legacy Python `vanguards` helper is not
> included in the zero-Python Rust image. Tor starts and rotates circuits
> normally, but enhanced guard discovery protection is unavailable until a
> native replacement ships. `Src/wiregate.sh` detects the missing helper and
> logs a skip message instead of failing startup.

### What are Vanguards?

Vanguards protect against guard discovery attacks by adding guard layers,
rotating middle nodes, and detecting attacks on guards. The upstream project is
[mikeperry-tor/vanguards](https://github.com/mikeperry-tor/vanguards).

### Planned support

A Rust implementation (or an optional sidecar image) is tracked in the 3.0
follow-up list. Deployments that require vanguards today should remain on the
Orangutan V2 line, which still ships the Python helper.

---

## DNS Over Tor

Route DNS queries through Tor for additional privacy.

### Enable DNSCrypt over Tor

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_DNSCRYPT=true
```

### DNS Chain

When fully configured, DNS queries follow this path:

```
Client → WireGuard → Pi-hole/AdGuard → Unbound → DNSCrypt → Tor → ODoH Relay → DNS Resolver
```

This ensures:
- ISP cannot see DNS queries
- DNS resolver cannot see your IP
- Complete DNS query anonymity

---

## Circuit Rotation

WireGate automatically rotates Tor circuits for privacy.

### Automatic Rotation

At random intervals between 100 and 1642 seconds (~2-27 minutes), WireGate obtains a new Tor circuit. This:
- Prevents long-term traffic correlation
- Changes your exit IP periodically
- Maintains session continuity

### Manual Circuit Renewal

Through the dashboard:
1. Navigate to Tor settings
2. Click "New Circuit"
3. Traffic will use a new circuit immediately

---

## Dashboard Controls

The WireGate dashboard provides Tor management features.

### Tor Status

View current Tor status including:
- Connection state
- Current circuit
- Bridge status
- Plugin information

### Tor Controls

Available actions:
- **Start/Stop Tor**: Enable or disable Tor proxy
- **Restart Tor**: Restart the Tor process
- **New Circuit**: Request a new Tor circuit
- **Refresh Bridges**: Obtain new bridge lines

### Tor Logs

View Tor logs in real-time:
1. Navigate to Tor settings
2. Click "View Logs"
3. Monitor bootstrap progress and errors

---

## Troubleshooting

### Tor Won't Connect

1. **Check internet connectivity**:
   ```bash
   docker exec wiregate ping -c 3 8.8.8.8
   ```

2. **View Tor logs**:
   ```bash
   docker exec wiregate cat /var/log/tor/notices.log
   ```

3. **Try different transport plugin**:
   - Switch from obfs4 to snowflake
   - Enable/disable bridges

### Slow Performance

1. **Change exit nodes**: Some countries have faster relays
2. **Switch transport plugin**: Snowflake often provides better latency
3. **Disable bridges**: If not in a censored network, bridges add overhead

### Connection Drops (Obfs4)

Obfs4 is known for connection instability. Solutions:
- Switch to Snowflake or WebTunnel
- Enable bridges for more connection options
- Restart Tor if connections become stuck

### Bridge Errors

If bridge connection fails:
1. Refresh bridges from the dashboard
2. Try a different transport plugin
3. Check if bridges are being blocked

### Circuit Build Failures

If circuits fail to build:
1. Check Tor logs for errors
2. Verify exit node countries have available relays
3. Try removing exit node restrictions temporarily

---

## Security Considerations

### Traffic Analysis

While Tor provides anonymity, be aware of:
- **Timing attacks**: Long-running connections can be correlated
- **Traffic pattern analysis**: Large transfers may be identifiable
- **Exit node risks**: Exit nodes can see unencrypted traffic

### Best Practices

1. **Use HTTPS**: Always use encrypted connections to final destinations
2. **Rotate circuits**: Let automatic rotation protect your sessions
3. **Limit exit countries carefully**: Too few exit nodes reduces anonymity set
4. **Use bridges in censored networks**: Prevents direct Tor connection detection
5. **Guard protection**: vanguards are not bundled in 3.0; keep V2 if they are required

### What Tor Protects

- Your IP address from destination websites
- Your browsing activity from your ISP
- Connection metadata from network observers

### What Tor Doesn't Protect

- Traffic content (use HTTPS)
- Traffic from malicious exit nodes (use HTTPS)
- Correlation attacks with global visibility
- Application-layer leaks (WebRTC, DNS outside Tor)

---

## Configuration Examples

### Censored Network (Maximum Circumvention)

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_BRIDGES=true
  - WGD_TOR_PLUGIN=snowflake
```

### Privacy-Focused (Switzerland Exit)

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_EXIT_NODES={ch}
  - WGD_TOR_DNS_EXIT_NODES={ch}
```

### Maximum Anonymity

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_BRIDGES=true
  - WGD_TOR_PLUGIN=snowflake
  - WGD_TOR_EXIT_NODES={ch},{is},{nl}
  - WGD_TOR_DNS_EXIT_NODES={ch}
  - WGD_TOR_DNSCRYPT=true
```

### Performance-Focused

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_BRIDGES=false
  - WGD_TOR_PLUGIN=snowflake
  - WGD_TOR_EXIT_NODES={de},{nl},{fr}
```

---

## References

- [Tor Project](https://www.torproject.org/)
- [Tor Manual](https://2019.www.torproject.org/docs/tor-manual.html.en)
- [Pluggable Transports](https://tb-manual.torproject.org/circumvention/)
- [Tor Bridges](https://bridges.torproject.org/)
- [Vanguards](https://github.com/mikeperry-tor/vanguards)
