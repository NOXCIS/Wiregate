# WireGate

![GitHub Repo stars](https://img.shields.io/github/stars/NOXCIS/WireGate?style=social)
![Docker Pulls](https://img.shields.io/docker/pulls/noxcis/wiregate.svg?style=flat&label=pulls&logo=docker)
![Docker Image Size](https://img.shields.io/docker/image-size/noxcis/wiregate/latest.svg?style=flat&label=image&logo=docker)
![Hits](https://hits.seeyoufarm.com/api/count/incr/badge.svg?url=https://github.com/NOXCIS/WireGate&icon=github.svg&icon_color=%23FFFFFF&title=hits&edge_flat=false)

> **Supported Architectures**: `x86-64`, `arm64`  
> **Tested On**: Ubuntu LTS, Debian 12, Alpine  
> **Tested Devices**: Raspberry Pi 5, Apple M-series, x86 CPUs

**Show your support** - Give a star if this project helped you!

[<img src="https://cdn.buymeacoffee.com/buttons/v2/default-orange.png" style="width: auto; height: 50px;" alt="Buy Me A Coffee">](https://paypal.me/noxcisthedev)

---

## Table of Contents

- [About](#about)
- [Features](#features)
- [Zone Permissions](#zone-permissions)
- [Infrastructure](#infrastructure)
- [Quick Start](#quick-start)
- [Configuration](#configuration)
- [Access](#access)
- [API](#api)
- [Documentation](#documentation)
- [Screenshots](#screenshots)
- [Acknowledgements](#acknowledgements)
- [Contributing](#contributing)
- [License](#license)

---

## About

**WireGate** is a fully automated Docker-based WireGuard and AmneziaWG VPN server deployment and management platform. It provides a modern web dashboard for managing VPN configurations, peers, and network policies.

Key capabilities:
- **Secure by Design**: Dashboard and services are only accessible via VPN connection after initial setup. Master configuration is encrypted after being displayed at install.
- **Zero-Exposure Architecture**: Applications behind the WireGate private network need not expose any ports and can only be accessed via registered WireGuard connections.
- **Privacy-Focused**: Minimal logging by default, with optional Tor integration for enhanced anonymity.
- **ISP DNS Bypass**: Built-in encrypted DNS chain prevents ISP DNS query logging.

### Technology Stack

| Layer | Components |
|-------|------------|
| **Server** | Rust 1.90 / Axum + Tokio, SQLx, rustls |
| **Web dashboard** | Dioxus 0.7 compiled to WebAssembly (no Node runtime) |
| **Desktop app** | Dioxus 0.7 + native WebView (macOS, Linux, Windows) |
| **Native services** | Rust (`wiregate-server`, `healthcheck`, `torflux`, `traffic-weir`, `wg-tcp-tunnel`) |
| **Packaging** | Multi-stage scratch-based Rust image, non-root `wiregate` user (UID 1001); `.dmg`, `.deb`, `.AppImage`, `.msi` installers |
| **Database** | SQLite (simple mode) or PostgreSQL + Redis (scale mode) |

WireGate **3.0** is the Rust release: the Python/FastAPI server and Vue/Vite frontend have been replaced by one Rust workspace under `Src/rust/`. The final container contains no Python or Node runtime. The database schema and HTTP/WebSocket API remain compatible with the Orangutan V2 line, so existing deployments upgrade in place (users sign in once after the upgrade because session internals changed).

### Repository Layout

| Path | Contents |
|------|----------|
| `Src/rust/wiregate-server` | Axum/TLS server, SPA host, background workers |
| `Src/rust/wiregate-api` | REST/WebSocket/SSE routes and auth |
| `Src/rust/wiregate-store` | SQLx SQLite/PostgreSQL repositories and schema bootstrap |
| `Src/rust/wiregate-domain` | Config/peer model and lossless WireGuard/AmneziaWG parser |
| `Src/rust/wiregate-system` | Privileged operations, archives, process supervision |
| `Src/rust/wiregate-ui` | Shared Dioxus components and pages |
| `Src/rust/wiregate-web` | Browser/WASM entrypoint |
| `Src/rust/wiregate-desktop` | Native desktop entrypoint, profiles, keyring |
| `Src/rust/wiregate-client` | Native HTTP/WebSocket client used by desktop |
| `Src/wiregate.sh`, `Src/sbin` | Privileged container bootstrap and scoped sudo helpers |

---

## Features

### Core Features
- **WireGuard & AmneziaWG Support** - Standard WireGuard and obfuscated AmneziaWG protocols
- **Modern Web & Desktop Dashboard** - Shared Dioxus UI in the browser and as a native desktop app
- **Zone-Based Access Control** - Four permission zones (Admin, Members, LAN Users, Guest)
- **Multi-Language Support** - 13+ languages supported

### Security & Privacy
- **Tor Integration** - Optional Tor exit proxy with pluggable transports (Snowflake, WebTunnel, Obfs4)
- **Tor Guard Protection (V2 only)** - The legacy Python `vanguards` helper is not shipped in 3.0; keep Orangutan V2 if guard-discovery protection is required
- **Non-Root Container** - Run as unprivileged user for enhanced security
- **Rate Limiting** - Per-client API and login windows, brute-force lockout, and compatible status/metrics endpoints (process-local in 3.0)
- **LDAP/Active Directory** - Enterprise authentication integration
- **2FA/TOTP Support** - Two-factor authentication

### Traffic Management
- **Traffic Weir** - Per-peer upload/download rate limiting
- **Multiple Schedulers** - HTB, HFSC, and CAKE traffic schedulers
- **CPS Pattern Library** - Client profile signatures for fingerprint resistance
- **Mesh Networking** - Create mesh networks from multiple configurations

### Database & Scalability
- **Simple Mode** - SQLite for single-instance deployments
- **Scale Mode** - PostgreSQL + Redis for clustered deployments
- **Kubernetes Ready** - Full K8s deployment manifests included
- **Health Checks** - Built-in health monitoring endpoints

### Backup & Administration
- **Configuration Backup/Restore** - 7z encrypted backups
- **Peer Job Scheduling** - Schedule peer restrictions, deletions, and rate limits
- **Email Integration** - Send peer configurations via email
- **Real-Time Metrics** - Traffic monitoring and system metrics

---

## Zone Permissions

WireGate provides four access zones with different network permissions:

| Zone | Internet Access | Dashboard Access | Docker Network Access | Peer to Peer Access |
|------|-----------------|------------------|----------------------|---------------------|
| **Admin** | Yes | Yes | Yes | Yes |
| **Members** | Yes | No | Yes | Yes |
| **LAN Users** | No | No | No | Yes |
| **Guest** | Yes | No | No | No |

---

## Infrastructure

```mermaid
flowchart TB
    subgraph Internet
        WWW[Internet]
    end
    
    subgraph WireGate["WireGate Container"]
        WG[WireGuard/AmneziaWG]
        Dashboard[Web Dashboard]
        Tor[Tor Proxy]
        TrafficWeir[Traffic Weir]
    end
    
    subgraph DNS["DNS Stack (Optional)"]
        AdGuard[AdGuard/Pi-hole]
        Unbound[Unbound]
        DNSCrypt[DNSCrypt]
    end
    
    subgraph Database["Database (Scale Mode)"]
        PostgreSQL[(PostgreSQL)]
        Redis[(Redis)]
    end
    
    subgraph Clients
        Admin[Admin Zone]
        Members[Members Zone]
        LAN[LAN Users Zone]
        Guest[Guest Zone]
    end
    
    Admin & Members & LAN & Guest --> WG
    WG --> Dashboard
    WG --> TrafficWeir
    TrafficWeir --> Tor
    Tor --> WWW
    WG --> AdGuard
    AdGuard --> Unbound
    Unbound --> DNSCrypt
    DNSCrypt --> WWW
    Dashboard --> PostgreSQL
    Dashboard --> Redis
```

---

## Quick Start

### Prerequisites
- Docker and Docker Compose installed
- `NET_ADMIN` and `SYS_MODULE` capabilities available
- `/dev/net/tun` device accessible

### Non-Root Mode

Production images run as the unprivileged `wiregate` user (UID 1001). `Dockerfile.nonroot` is the canonical definition; `Dockerfile` is the same image for tooling that expects the default name. Both build the Dioxus WASM client and the Rust server in multi-stage builds and copy only static binaries into the final scratch-based image.

```bash
# Production build
DOCKER_BUILDKIT=1 docker build -f Dockerfile.nonroot -t wiregate:latest .

# Default compose stack
docker compose build wiregate

# Desktop installers for the current OS (macOS .dmg, Linux .deb/.AppImage, Windows .msi/.exe)
bash scripts/build-desktop-installer.sh

# Web client only, copied to Src/static/app/dist for a local server run
bash scripts/build-web.sh
```

The container still requires `NET_ADMIN` and `SYS_MODULE` capabilities. Privileged operations (WireGuard, iptables, tc, Tor) are delegated through scoped sudo helpers — see [SECURITY.md](SECURITY.md) for the trust model.

### Docker Compose (Standalone)

Create a `docker-compose.yml`:

```yaml
networks:
  private_network:
    driver: bridge
    ipam:
      config:
        - subnet: 10.2.0.0/24

services:
  wiregate:
    image: noxcis/wiregate:latest
    container_name: wiregate
    hostname: wiregate
    cap_add:
      - NET_ADMIN
      - SYS_MODULE
    devices:
      - /dev/net/tun:/dev/net/tun
    restart: unless-stopped
    volumes:
      - /lib/modules:/lib/modules:ro
      - wiregate_conf:/etc/wireguard
      - wiregate_db:/WireGate/db
      - wiregate_rules:/WireGate/iptable-rules
    environment:
      - TZ=UTC
      - DASHBOARD_TYPE=simple
      - AMNEZIA_WG=true
      - WGD_USER=admin
      - WGD_PASS=admin
      - WGD_REMOTE_ENDPOINT=your-server-ip
      - WGD_REMOTE_ENDPOINT_PORT=443
      - WGD_DNS=1.1.1.1
      - WGD_PORT_RANGE_STARTPORT=4430
    ports:
      - "4430-4433:4430-4433/udp"
      - "8443:443/tcp"
    sysctls:
      - net.ipv4.ip_forward=1
      - net.ipv4.conf.all.src_valid_mark=1
      - net.ipv6.conf.all.forwarding=1
    networks:
      private_network:
        ipv4_address: 10.2.0.3

volumes:
  wiregate_conf:
  wiregate_db:
  wiregate_rules:
```

Start the container:

```bash
docker compose up -d
```

> For full stack deployment with DNS filtering and scale mode, see [Installation Guide](Docs/INSTALLATION.md).

### Development & Testing

Run the integration test harness against the live compose stack:

```bash
bash scripts/tests/run_all_tests.sh
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v   # teardown
```

See [Test Harness Guide](Docs/TEST_RIG.md) for suite details, environment variables, and mesh/tunnel rigs. Targeted performance slices live under `scripts/benchmark/`; the mesh stress suite (`scripts/tests/test_mesh_stress.sh`) validates 20-node interconnect and ICMP paths.

---

## Configuration

### Essential Environment Variables

| Variable | Description | Default |
|----------|-------------|---------|
| `DASHBOARD_TYPE` | Database mode: `simple` (SQLite) or `scale` (PostgreSQL+Redis) | `simple` |
| `DASHBOARD_MODE` | Run mode: `development` or `production` | `production` |
| `AMNEZIA_WG` | Enable AmneziaWG obfuscation | `false` |
| `WGD_USER` | Dashboard admin username | `admin` |
| `WGD_PASS` | Dashboard admin password | `admin` |
| `WGD_REMOTE_ENDPOINT` | Public IP/domain for peer configs | Required |
| `WGD_REMOTE_ENDPOINT_PORT` | Dashboard HTTPS listen port (container-side) | `6060` |
| `WGD_DNS` | DNS server for peers | `1.1.1.1` |
| `WGD_PORT_RANGE_STARTPORT` | Starting port for WireGuard interfaces | `4430` |
| `TZ` | Timezone | `UTC` |

### Tor Configuration

| Variable | Description | Default |
|----------|-------------|---------|
| `WGD_TOR_PROXY` | Enable Tor exit proxy | `false` |
| `WGD_TOR_PLUGIN` | Transport plugin: `snowflake`, `webtunnel`, `obfs4` | `snowflake` |
| `WGD_TOR_BRIDGES` | Use Tor bridges | `false` |
| `WGD_TOR_EXIT_NODES` | Exit node countries (e.g., `{us},{ch}`) | - |

> For complete configuration reference, see [Configuration Guide](Docs/CONFIGURATION.md).

---

## Access

After connecting to WireGate via the Admin zone:

| Service | URL |
|---------|-----|
| WireGate Dashboard | `https://wire.gate/` |
| AdGuard (if configured) | `http://ad.guard/` |
| Pi-hole (if configured) | `http://pi.hole/` |

> Initial credentials are displayed in the console output or set via environment variables.

---

## API

WireGate provides a comprehensive REST API for programmatic access to all features.

### Authentication

```bash
# API Key authentication
curl -X GET https://your-server/api/getConfigurations \
  -H "wg-dashboard-apikey: your-api-key"

# Session authentication
curl -X POST https://your-server/api/authenticate \
  -H "Content-Type: application/json" \
  -d '{"username": "admin", "password": "password"}'
```

### Key Endpoints

| Category | Endpoint | Description |
|----------|----------|-------------|
| **Configurations** | `GET /api/getConfigurations` | List all WireGuard configurations |
| **Configurations** | `POST /api/addConfiguration` | Create new configuration |
| **Peers** | `POST /api/addPeers/{config}` | Add peers to configuration |
| **Peers** | `GET /api/downloadPeer/{config}` | Download peer config file |
| **Traffic** | `POST /api/set_peer_rate_limit` | Set peer rate limits |
| **Traffic** | `GET /api/getConfigurationRealtimeTraffic` | Get real-time traffic stats |
| **System** | `GET /api/systemStatus` | Get system status (CPU, memory, disk) |
| **Health** | `GET /api/health` | Health check endpoint |
| **Backup** | `GET /api/createConfigurationBackup` | Create configuration backup |
| **Database** | `GET /api/database/stats` | Get database statistics |
| **Tor** | `GET /api/tor/process/status` | Get Tor process status |

### Response Format

All API responses follow a consistent format:

```json
{
  "status": true,
  "message": "Optional message",
  "data": { }
}
```

### Rate Limiting

The API implements rate limiting to prevent abuse. Default: 100 requests per minute.

> For complete API documentation with all endpoints, request/response schemas, and examples, see [API Documentation](Docs/API_DOCUMENTATION.md).

---

## Documentation

| Document | Description |
|----------|-------------|
| [Installation Guide](Docs/INSTALLATION.md) | Docker, Kubernetes, and bare-metal installation |
| [Configuration Guide](Docs/CONFIGURATION.md) | Complete environment variable reference |
| [Tor Setup](Docs/TOR_SETUP.md) | Tor integration and configuration |
| [Architecture](Docs/ARCHITECTURE.md) | Rust workspace, API layers, runtime layout |
| [Desktop App](Docs/DESKTOP.md) | Desktop profiles, TLS trust, packaging and release CI |
| [API Documentation](Docs/API_DOCUMENTATION.md) | REST API reference |
| [Database Architecture](Docs/DATABASE/DATABASE_ARCHITECTURE.md) | Database design and modes |
| [Security](Docs/SECURITY/SECURITY.md) | Application security features and hardening |
| [Container Hardening](SECURITY.md) | Non-root image trust model and sudo helpers |
| [Test Harness](Docs/TEST_RIG.md) | Integration test suite and compose overlay |
| [Traffic Analysis](Docs/Traffic-Analysis.md) | Privacy and traffic correlation analysis |
| [Distroless WireGuard](Docs/Docker/DISTROLESS_WIREGUARD.md) | Reusing minimal scratch-base patterns |
| [Kubernetes Deployment](k8s/README.md) | Kubernetes deployment guide |
| [Changelog](Docs/CHANGELOG.md) | Version history |
| [Merging oxidized](Docs/MERGE_OXIDIZED.md) | Checklist for landing the oxidized branch into main |

---

## Screenshots

![Sign In](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot-SignIn.png?raw=true)

![New Configuration](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot-New-Config.png?raw=true)

![Configuration List](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot-Config-List.png?raw=true)

![Peer Management](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot%202025-01-26%20at%205.45.52%E2%80%AFAM.png?raw=true)

![Peer Details](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot%202025-01-26%20at%205.46.17%E2%80%AFAM.png?raw=true)

![Traffic Stats](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot%202025-01-26%20at%205.47.51%E2%80%AFAM.png?raw=true)

![QR Code](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot%202025-01-26%20at%205.48.30%E2%80%AFAM.png?raw=true)

![Settings](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot-Config-Settings.png?raw=true)

![Backup Restore](https://github.com/NOXCIS/Wiregate/blob/main/Docs/screenshots/Screenshot-Backup-Restore.png?raw=true)

---

## Acknowledgements

WireGate builds upon the work of these excellent projects:

- [WireGuard](https://www.wireguard.com/) - Fast, modern VPN protocol
- [AmneziaWG](https://github.com/amnezia-vpn/amneziawg-go) - Obfuscated WireGuard
- [WGDashboard](https://github.com/donaldzou) - Original dashboard by Donald Zou
- [AdGuard Home](https://github.com/AdguardTeam/AdGuardHome) - Network-wide ad blocking
- [Pi-hole](https://github.com/pi-hole) - DNS sinkhole
- [Unbound](https://github.com/NLnetLabs/unbound) - Validating DNS resolver
- [DNSCrypt](https://github.com/DNSCrypt/dnscrypt-proxy) - DNS encryption
- [Tor Project](https://www.torproject.org/) - Anonymity network

---

## Contributing

Contributions are welcome! Feel free to fork the repository, make changes, and submit a pull request.

---

## License

This project is licensed under the GNU General Public License v3.0 or later - see the [LICENSE](LICENSE) and [NOTICE](NOTICE) files for details.
