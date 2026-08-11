# Cloudflare Zero Trust Tunnel integration

WireGate's UDP-over-TCP tunnel (`wg-tcp-tunnel`) can be fronted by a
Cloudflare Zero Trust Tunnel (`tcp://` ingress) so WireGuard/AmneziaWG peers
reach the VPN when UDP is blocked — without opening any inbound firewall port
on the server and without exposing the raw TCP port publicly.

Two paths exist for clients:

1. **Native direct-connect (validated — preferred).** `wg-tcp-tunnel` in
   client mode dials the Cloudflare hostname directly over WSS
   (`--web-socket --tls`). No `cloudflared` is needed on the client machine.
2. **cloudflared relay (fallback).** `scripts/client/cloudflare-relay.sh`
   runs `cloudflared access tcp` + the `wg-tcp-tunnel` client locally. Only
   required for hostnames whose Access policy uses the interactive SSO
   browser flow, which exists only in `cloudflared`.

---

## 1. Spike findings (2026-08-11, live tunnel `wg.noxcis.com`)

These are empirically verified results from a live deployment:

| Test | Command | Result |
|------|---------|--------|
| Generic RFC 6455 handshake, no token | `curl --http1.1 -H "Connection: Upgrade" -H "Upgrade: websocket" -H "Sec-WebSocket-Version: 13" -H "Sec-WebSocket-Key: …" https://wg.noxcis.com/` | **`HTTP/1.1 101 Switching Protocols`** (server: cloudflare, CF-RAY edge) — the edge accepts a plain WebSocket upgrade; **no Origin, subprotocol, or User-Agent requirement observed** |
| Plaintext (no TLS) on 443 | Same headers over `http://` | `301 Moved Permanently` → `https://` (TLS-only edge) |
| Native client, WSS | `wg-tcp-tunnel -U 127.0.0.1:51820 -t wg.noxcis.com:443 --web-socket --tls -vv` | **Connects, stays up**, binary frames flow; connection persisted without errors during the test soak |
| Native client, ws (no TLS) | Same without `--tls` | `ws connect: HTTP error: 400 Bad Request` — plaintext WS is rejected |

**Conclusions:**

- The Cloudflare edge accepts generic RFC 6455 clients on `tcp://` ingress.
  `wg-tcp-tunnel --web-socket --tls -t <hostname>:443` is a complete native
  client path; **`cloudflared` is not required on clients** (mobile included).
- **TLS is mandatory** on port 443 (`--web-socket --tls` / WSS).
- For Access-gated hostnames use a **Service Auth** policy and pass the
  service-token JWT as `--web-socket-header "cf-access-token: <token>"`
  (headless; the SSO browser flow exists only in `cloudflared`).
- **Gap found & fixed:** the Rust client could not dial DNS hostnames
  (`--dst-tcp` was an IP-only `SocketAddr`). Hostname support was added
  (`TcpEndpoint` in `Src/rust/wg-tcp-tunnel/src/cli.rs`, per-connection
  resolution in `udp2tcp.rs`, SNI from the literal host in `tls.rs`); all
  crate tests pass.

**Remaining verification (operator canary):** a full WireGuard handshake
through the native path against a real peer (requires a peer configured on the
BEDFORD server), a 30+ minute idle soak (keep-alive vs CF idle timeouts), and
a service-token header test against an Access-gated hostname.

---

## 2. Architecture

```
Peer (client machine)
  ├─ awg/wg client → 127.0.0.1:51820 (UDP)
  │
  ├─ NATIVE (preferred):
  │    wg-tcp-tunnel -U 127.0.0.1:51820 -t wg.example.com:443 --web-socket --tls \
  │        [-H "cf-access-token: <service-token>"] [-r <udp_port>]
  │
  └─ RELAY (fallback, SSO-gated hostnames):
       cloudflared access tcp --hostname wg.example.com --url 127.0.0.1:51821
         [--service-token-id … --service-token-secret …]
       wg-tcp-tunnel -U 127.0.0.1:51820 -t 127.0.0.1:51821 [-r <udp_port>]

                    │ WSS (RFC 6455, binary frames, Cf-Access-Token)
                    ▼
        Cloudflare edge (routes on SNI/Host)
                    │
        Cloudflare Tunnel (remote-managed, outbound-only)
                    ▼
        cloudflared (in the WireGate container, token via TUNNEL_TOKEN env)
                    │
                    ▼
        wg-tcp-tunnel server  -T 127.0.0.1:<tcp_port>  -u 127.0.0.1:<wg_udp>
                    │
                    ▼
        WireGuard / AmneziaWG server (UDP)
```

The wg-tcp-tunnel server for Cloudflare-exposed configs binds **127.0.0.1** —
the raw TCP port is never publicly reachable, only via the Cloudflare carrier.

## 3. Management models

| | API-managed (`managed: api`) | Token-only (`managed: token`) |
|---|---|---|
| Who creates the tunnel | Dashboard (Cloudflare API v4) | Operator (Cloudflare dashboard) |
| Credentials | `CF_API_TOKEN` (Tunnel:Edit + DNS:Edit) | `CF_TUNNEL_TOKEN` (or per-request) |
| Hostname/ingress | Auto via API (DNS CNAME auto-created with DNS:Edit) | Auto when `CF_API_TOKEN` also present; otherwise configure ingress in the CF dashboard (status-only) |
| Use case | One-click "enable → URL" | Operator already runs a tunnel, wants WireGate to attach |

Both models use **remote-managed** tunnels (`config_src: "cloudflare"`); the
dashboard runs `cloudflared --no-autoupdate tunnel run` as a subprocess with
the token passed via the `TUNNEL_TOKEN` environment variable (never argv).

## 4. Dashboard setup (API-managed)

1. Create a Cloudflare API token with:
   - Account → **Cloudflare Tunnel: Edit**
   - Zone → **DNS: Edit** (scoped to the single zone)
2. Add to `.env`:
   ```dotenv
   CF_API_TOKEN=<scoped token>
   CF_ACCOUNT_ID=<account id>
   CF_ZONE_ID=<zone, e.g. example.com>
   CF_ENC_KEY=<long random string — master key for at-rest encryption>
   ```
3. Restart the container. In the configuration view, open **Cloudflare Tunnel**
   (next to the TCP Tunnel card) → **Expose via Cloudflare**.
   - Hostname defaults to `<config>.<zone>`; the dashboard creates (or reuses)
     a shared tunnel named `wiregate`, adds the `tcp://127.0.0.1:<tcp_port>`
     public hostname, and starts `cloudflared`.
4. **Verify** button checks `GET /user/tokens/verify` and surfaces missing
   `CF_ACCOUNT_ID`/`CF_ZONE_ID`.
5. Disable → removes the hostname, stops `cloudflared` when no routes remain.

## 5. Client setup

### Native (preferred — no cloudflared)

```bash
wg-tcp-tunnel -U 127.0.0.1:51820 -t wg.example.com:443 --web-socket --tls \
    --tcp-keep-alive 30 [-r <udp_port>]
```

Point the WireGuard/AmneziaWG client at `127.0.0.1:51820`. For Access-gated
hostnames add `-H "cf-access-token: <service-token-JWT>"` (Service Auth
policy; the JWT is `id.secret`).

### Relay script (fallback / SSO-gated hostnames)

```bash
# From a generated WireGate peer config (WgTcpTunnelCloudflare* keys):
bash scripts/client/cloudflare-relay.sh --peer-config peer.conf start
bash scripts/client/cloudflare-relay.sh status
bash scripts/client/cloudflare-relay.sh stop

# Native mode (default) or cloudflared mode:
CF_RELAY_MODE=cloudflared \
CF_SERVICE_TOKEN_ID=... CF_SERVICE_TOKEN_SECRET=... \
bash scripts/client/cloudflare-relay.sh start
```

Environment: `CF_ACCESS_HOSTNAME`, `CF_ACCESS_PORT` (443),
`WGTT_LOCAL_UDP` (51820), `WGTT_ROUTING_ID`, `WGTT_CF_ACCESS_TOKEN`,
`WGTT_BIN`, `CLOUDFLARED_BIN`. Logs/PID files under
`$XDG_RUNTIME_DIR/wiregate-cf-relay/`.

#### systemd unit (desktop client)

```ini
[Unit]
Description=WireGate Cloudflare relay
After=network-online.target

[Service]
Environment=CF_ACCESS_HOSTNAME=wg.example.com
Environment=WGTT_LOCAL_UDP=51820
ExecStart=/path/to/scripts/client/cloudflare-relay.sh --native start
ExecStop=/path/to/scripts/client/cloudflare-relay.sh stop
Restart=on-failure
User=youruser

[Install]
WantedBy=default.target
```

Desktop shortcut: `bash scripts/client/cloudflare-relay.sh --native start`
(cloudflared mode opens the SSO browser on first connect).

#### Installing cloudflared on clients (relay mode only)

Download from
<https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/>
and verify the release checksum (do not use floating installers). The relay
script passes `--no-autoupdate`.

## 6. Security design

- **API token**: `.env` only, or the dashboard settings file encrypted at
  rest (Fernet key derived from `CF_ENC_KEY`, file mode 0600). Never stored in
  the DB, never returned by any endpoint (masked `••••`).
- **Tunnel tokens**: `cloudflare_tunnels.token_enc`, Fernet-encrypted with the
  same key. `cloudflared` is spawned with `TUNNEL_TOKEN` env — no `/proc`
  exposure.
- **Log redaction**: `redact_secrets()` in
  `Src/wiregate/modules/Utilities/CloudflareTunnelManager.py` masks JWTs and
  `Authorization`/`cf-access-token`/`Bearer` material in logs.
- **Least privilege**: token template above; `verify` surfaces scope info.
- **Network posture**: Cloudflare-exposed wg-tcp-tunnel servers bind
  `127.0.0.1`; `cloudflared` runs as the non-root `wiregate` user.
- **Rotation**: API token → operator + `verify` re-check. Tunnel token →
  re-fetch via API or new `CF_TUNNEL_TOKEN` + restart; the token is a bearer
  credential (anyone holding it can run the tunnel — keep `.env`/DB perms
  tight).
- **Supply chain**: do **not** pull `cloudflared` as a floating tag in the
  image; pin by digest + checksum with `--no-autoupdate` (see `SECURITY.md`
  residual risks). The client-side native path removes this entirely on
  clients.

## 7. Mobile clients

Phones cannot run `cloudflared access tcp`. The native WSS direct-connect path
fixes this: any WireGuard client can dial `wg.example.com:443` through the
tunnel if the OS/App supports arbitrary TCP+WSS — `wg-tcp-tunnel` still runs
locally on the phone (e.g. Termux) or the deployment uses
AmneziaWG-style TCP-capable clients. Alternative (not implemented, see plan):
WARP-to-Tunnel private-network routes exposing the WG UDP port.

## 8. Limits, costs, and known constraints

- Free plans cap the number of tunnels/public hostnames — verify current
  limits before enabling many configs (one hostname per config by default;
  shared-hostname + `-r` routing mode is the fallback).
- `tcp://` ingress streams are WebSocket-framed; idle connections may be
  reaped by the edge. `wg-tcp-tunnel`'s app-level keep-alive frames
  (`--tcp-keep-alive`) mitigate this — soak-test long idle periods.
- DNS propagation on hostname add/remove is not instant; the manager
  reconciles on demand and at startup.
- TLS terminates at the Cloudflare edge; wg-tcp-tunnel's own TLS mode is not
  needed behind CF (kept for direct-connect deployments).

## 9. Testing

Env-gated live suite (requires real credentials):

```bash
WG_CF_E2E=1 NO_LIFECYCLE=1 bash scripts/tests/run_suite.sh cloudflare_tunnel
```

CI job `test-api:cloudflare` is manual-only and uses masked `CF_*` variables
(see `Docs/CI.md`).

## 10. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `ws connect: HTTP error: 400 Bad Request` | Missing `--tls` — port 443 is TLS-only |
| Handshake hangs then times out | Access policy interactive SSO — use Service Auth + `cf-access-token` header, or the cloudflared relay |
| `Cloudflare API ... failed: ... (HTTP 403)` | API token lacks Tunnel:Edit/DNS:Edit or is not zone-scoped |
| `cloudflared` exits immediately | Invalid/expired tunnel token; check `<db>/cloudflared.log` |
| Hostname not resolving | DNS propagation; confirm DNS:Edit scope (CNAME to `<tunnel-id>.cfargotunnel.com`) |
| Peers connect but no handshake | `-r` routing id missing on shared servers; wrong `WgTcpTunnelUdpPort` |
