# WireGate Installation Guide

This guide covers all installation methods for WireGate.

## Table of Contents

- [Prerequisites](#prerequisites)
- [Docker Compose - Standalone](#docker-compose---standalone)
- [Docker Compose - Full Stack](#docker-compose---full-stack)
- [Docker Compose - Scale Mode](#docker-compose---scale-mode)
- [Kubernetes](#kubernetes)
- [Bare Metal](#bare-metal)
- [Non-Root Container](#non-root-container)
- [Integration Testing](#integration-testing)
- [Post-Installation](#post-installation)

---

## Prerequisites

### System Requirements

- **OS**: Linux (Ubuntu 20.04+, Debian 11+, Alpine 3.18+, or similar)
- **Architecture**: x86-64 or arm64
- **Memory**: Minimum 512MB RAM (1GB+ recommended)
- **Storage**: Minimum 1GB free space

### Software Requirements

- Docker Engine 20.10+
- Docker Compose v2.0+
- Kernel with WireGuard support (5.6+ recommended, or wireguard-dkms)

### Network Requirements

- UDP ports for WireGuard interfaces (default: 4430-4433)
- TCP port for dashboard (default: 443 or 8443)
- `NET_ADMIN` and `SYS_MODULE` capabilities
- Access to `/dev/net/tun` device

---

## Docker Compose - Standalone

The simplest deployment using SQLite database.

### 1. Create project directory

```bash
mkdir wiregate && cd wiregate
```

### 2. Create docker-compose.yml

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
      - ./configs/logs:/WireGate/log
      - ./configs/master-key:/WireGate/master-key
    environment:
      - TZ=UTC
      - DASHBOARD_TYPE=simple
      - DASHBOARD_MODE=production
      - AMNEZIA_WG=true
      - WGD_AUTH_REQ=true
      - WGD_USER=admin
      - WGD_PASS=admin
      - WGD_REMOTE_ENDPOINT=your-server-ip
      - WGD_REMOTE_ENDPOINT_PORT=443
      - WGD_PEER_ENDPOINT_ALLOWED_IP=0.0.0.0/0, ::/0
      - WGD_DNS=1.1.1.1
      - WGD_IPTABLES_DNS=1.1.1.1
      - WGD_KEEP_ALIVE=21
      - WGD_MTU=1420
      - WGD_PORT_RANGE_STARTPORT=4430
    ports:
      - "4430-4433:4430-4433/udp"
      - "8443:443/tcp"
    sysctls:
      - net.ipv4.ip_forward=1
      - net.ipv4.conf.all.src_valid_mark=1
      - net.ipv6.conf.all.forwarding=1
      - net.ipv6.conf.default.forwarding=1
    healthcheck:
      test: ["CMD", "/WireGate/healthcheck", "--dashboard"]
      interval: 30s
      timeout: 10s
      retries: 3
      start_period: 30s
    networks:
      private_network:
        ipv4_address: 10.2.0.3

volumes:
  wiregate_conf:
  wiregate_db:
  wiregate_rules:
```

### 3. Start the container

```bash
docker compose up -d
```

### 4. View logs for initial credentials

```bash
docker compose logs wiregate
```

---

## Docker Compose - Full Stack

Full deployment with DNS filtering (AdGuard/Pi-hole), DNSCrypt, and Unbound.

### 1. Create project directory

```bash
mkdir wiregate && cd wiregate
mkdir -p configs/adguard configs/dnscrypt configs/tor configs/logs configs/master-key configs/ssl
```

> **Non-root image:** the container runs as `wiregate` (UID/GID **1001**) and
> rewrites files inside the bind-mounted `configs/` directories. Hand them to
> that user before first start:
>
> ```bash
> sudo chown -R 1001:1001 configs/ && chmod -R u+rwX configs/
> ```
>
> If you skip this, startup logs `Permission denied` errors (dnscrypt `sed`
> tempfile, Tor config publish) and the entrypoint prints a warning naming the
> unwritable paths.

### 2. Create docker-compose.yml

```yaml
networks:
  private_network:
    driver: bridge
    driver_opts:
      com.docker.network.bridge.enable_icc: "true"
    attachable: true
    internal: false
    ipam:
      config:
        - subnet: 10.2.0.0/24

services:
  dnscrypt:
    depends_on: [wiregate]
    image: klutchell/dnscrypt-proxy
    container_name: dnscrypt
    restart: unless-stopped
    hostname: dnscrypt
    volumes:
      - ./configs/dnscrypt:/config
    networks:
      private_network:
        ipv4_address: 10.2.0.42

  unbound:
    depends_on: [dnscrypt]
    image: noxcis/unbound:latest
    container_name: unbound
    restart: unless-stopped
    hostname: unbound
    cap_add:
      - NET_ADMIN
    healthcheck:
      test: ["CMD", "drill", "@127.0.0.1", "dnssec.works"]
      interval: 30s
      timeout: 30s
      retries: 3
      start_period: 30s
    networks:
      private_network:
        ipv4_address: 10.2.0.200

  adguard:
    depends_on: [unbound]
    container_name: adguard
    image: adguard/adguardhome
    restart: unless-stopped
    hostname: adguard
    volumes:
      - ./configs/adguard/Data:/opt/adguardhome/work
      - ./configs/adguard:/opt/adguardhome/conf
    networks:
      private_network:
        ipv4_address: 10.2.0.100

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
      - ./configs/ssl:/WireGate/SSL_CERT
      - ./configs/dnscrypt:/WireGate/dnscrypt
      - ./configs/tor:/etc/tor
      - ./configs/logs:/WireGate/log
      - ./configs/master-key:/WireGate/master-key
    environment:
      - TZ=UTC
      - DASHBOARD_TYPE=simple
      - DASHBOARD_MODE=production
      - AMNEZIA_WG=true
      - WGD_AUTH_REQ=true
      - WGD_USER=admin
      - WGD_PASS=admin
      - WGD_REMOTE_ENDPOINT=your-server-ip
      - WGD_REMOTE_ENDPOINT_PORT=443
      - WGD_PEER_ENDPOINT_ALLOWED_IP=0.0.0.0/0, ::/0
      - WGD_DNS=10.2.0.100
      - WGD_IPTABLES_DNS=10.2.0.100
      - WGD_KEEP_ALIVE=21
      - WGD_MTU=1420
      - WGD_PORT_RANGE_STARTPORT=4430
      # Tor Settings (optional)
      - WGD_TOR_PROXY=false
      - WGD_TOR_PLUGIN=snowflake
      - WGD_TOR_BRIDGES=false
    ports:
      - "4430-4433:4430-4433/udp"
      - "8443:443/tcp"
    sysctls:
      - net.ipv4.ip_forward=1
      - net.ipv4.conf.all.src_valid_mark=1
      - net.ipv6.conf.all.forwarding=1
      - net.ipv6.conf.default.forwarding=1
    networks:
      private_network:
        ipv4_address: 10.2.0.3

volumes:
  wiregate_conf:
  wiregate_db:
  wiregate_rules:
```

### 3. Create DNSCrypt configuration

Create `configs/dnscrypt/dnscrypt-proxy.toml`:

```toml
listen_addresses = ['0.0.0.0:53']
max_clients = 250
ipv4_servers = true
ipv6_servers = false
dnscrypt_servers = true
doh_servers = true
require_dnssec = true
require_nolog = true
require_nofilter = true
force_tcp = false
timeout = 5000
keepalive = 30
server_names = ['cloudflare', 'cloudflare-ipv6', 'google', 'google-ipv6']

[sources]
  [sources.'public-resolvers']
  urls = ['https://raw.githubusercontent.com/DNSCrypt/dnscrypt-resolvers/master/v3/public-resolvers.md']
  cache_file = 'public-resolvers.md'
  minisign_key = 'RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3'
```

### 4. Start the stack

```bash
docker compose up -d
```

---

## Docker Compose - Scale Mode

For production deployments with PostgreSQL and Redis.

### 1. Create project directory

```bash
mkdir wiregate && cd wiregate
mkdir -p configs/{adguard,dnscrypt,tor,logs,master-key,ssl,postgres,redis}
# Non-root image: bind mounts must be writable by the container user (UID 1001)
sudo chown -R 1001:1001 configs/ && chmod -R u+rwX configs/
```

### 2. Create .env file

```bash
# Server Settings
UVICORN_WORKERS=1
UVICORN_LOG_LEVEL=INFO

# Dashboard Settings
DASHBOARD_MODE=production
DASHBOARD_TYPE=scale
ALLOWED_ORIGINS=*
RATE_LIMIT_REQUESTS=100
RATE_LIMIT_WINDOW=60
BRUTE_FORCE_MAX_ATTEMPTS=5
BRUTE_FORCE_LOCKOUT_TIME=900
SESSION_TIMEOUT=3600
SECURE_SESSION=true

# Redis Settings
REDIS_HOST=redis
REDIS_PORT=6379
REDIS_DB=0
REDIS_PASSWORD=your_redis_password_here

# PostgreSQL Settings
POSTGRES_HOST=postgres
POSTGRES_PORT=5432
POSTGRES_DB=wiregate
POSTGRES_USER=wiregate_user
POSTGRES_PASSWORD=your_postgres_password_here
POSTGRES_SSL_MODE=disable

# WireGate Settings
WGDCONF_PATH=/etc/wireguard
AMNEZIA_WG=true
TZ=UTC
WGD_AUTH_REQ=true
WGD_USER=admin
WGD_PASS=your_admin_password_here
WGD_REMOTE_ENDPOINT=your-server-ip
WGD_REMOTE_ENDPOINT_PORT=6060
WGD_PEER_ENDPOINT_ALLOWED_IP=0.0.0.0/0, ::/0
WGD_KEEP_ALIVE=21
WGD_MTU=1420
WGD_PORT_RANGE_STARTPORT=4430
WGD_DNS=1.1.1.1
WGD_IPTABLES_DNS=1.1.1.1
```

### 3. Create PostgreSQL init script

Create `configs/postgres/init.sql`:

```sql
-- Create extensions if needed
CREATE EXTENSION IF NOT EXISTS "uuid-ossp";

-- Grant privileges
GRANT ALL PRIVILEGES ON DATABASE wiregate TO wiregate_user;
```

### 4. Create Redis configuration

Create `configs/redis/redis.conf`:

```conf
bind 0.0.0.0
port 6379
requirepass your_redis_password_here
maxmemory 256mb
maxmemory-policy allkeys-lru
appendonly yes
appendfsync everysec
```

### 5. Create docker-compose.yml

```yaml
networks:
  private_network:
    driver: bridge
    driver_opts:
      com.docker.network.bridge.enable_icc: "true"
    attachable: true
    internal: false
    enable_ipv6: true
    ipam:
      config:
        - subnet: 10.2.0.0/24
        - subnet: 2001:db8:abc::/64
          gateway: 2001:db8:abc::1

services:
  redis:
    image: redis:7-alpine
    container_name: wiregate-redis
    hostname: redis
    restart: unless-stopped
    command: redis-server /usr/local/etc/redis/redis.conf
    env_file:
      - ./.env
    volumes:
      - redis_data:/data
      - ./configs/redis/redis.conf:/usr/local/etc/redis/redis.conf:ro
    networks:
      private_network:
        ipv4_address: 10.2.0.4
    healthcheck:
      test: ["CMD", "redis-cli", "-a", "your_redis_password_here", "ping"]
      interval: 10s
      timeout: 5s
      retries: 3
      start_period: 10s

  postgres:
    image: postgres:15-alpine
    container_name: wiregate-postgres
    hostname: postgres
    restart: unless-stopped
    env_file:
      - ./.env
    volumes:
      - postgres_data:/var/lib/postgresql/data
      - ./configs/postgres/init.sql:/docker-entrypoint-initdb.d/init.sql:ro
    networks:
      private_network:
        ipv4_address: 10.2.0.5
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U wiregate_user -d wiregate"]
      interval: 10s
      timeout: 5s
      retries: 3
      start_period: 10s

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
    depends_on:
      postgres:
        condition: service_healthy
      redis:
        condition: service_healthy
    volumes:
      - /lib/modules:/lib/modules:ro
      - wiregate_conf:/etc/wireguard
      - wiregate_db:/WireGate/db
      - wiregate_rules:/WireGate/iptable-rules
      - ./configs/ssl:/WireGate/SSL_CERT
      - ./configs/dnscrypt:/WireGate/dnscrypt
      - ./configs/tor:/etc/tor
      - ./configs/logs:/WireGate/log
      - ./configs/master-key:/WireGate/master-key
    env_file:
      - ./.env
    ports:
      - "4430-4433:4430-4433/udp"
      - "8443:443/tcp"
    sysctls:
      - net.ipv4.ip_forward=1
      - net.ipv4.conf.all.src_valid_mark=1
      - net.ipv6.conf.all.forwarding=1
      - net.ipv6.conf.default.forwarding=1
    healthcheck:
      test: ["CMD", "/WireGate/healthcheck", "--dashboard"]
      interval: 30s
      timeout: 10s
      retries: 3
      start_period: 30s
    networks:
      private_network:
        ipv4_address: 10.2.0.3

volumes:
  wiregate_conf:
  wiregate_db:
  wiregate_rules:
  redis_data:
  postgres_data:
```

### 6. Start the stack

```bash
docker compose up -d
```

---

## Kubernetes

WireGate can be deployed on Kubernetes for scalable, production-ready VPN solutions.

### Quick Start

```bash
cd k8s
./deploy-all.sh
```

### Access Dashboard (Docker Desktop)

```bash
kubectl port-forward -n wiregate service/wiregate 8000:80
# Open http://localhost:8000
```

### Documentation

See the [Kubernetes README](../k8s/README.md) for complete deployment instructions including:

- Single instance deployment
- Clustered deployment with PostgreSQL and Redis
- Network policies
- Persistent volumes
- SSL certificate management

---

## Bare Metal

For bare metal installation without Docker.

### Prerequisites

Install required packages for your distribution:

**Ubuntu/Debian:**
```bash
sudo apt update
sudo apt install -y wireguard-tools iptables ip6tables iproute2 tzdata sudo
```

**Alpine:**
```bash
sudo apk add wireguard-tools iptables ip6tables iproute2 tzdata sudo
```

**Fedora:**
```bash
sudo dnf install -y wireguard-tools iptables ip6tables iproute tzdata sudo
```

### Optional: AmneziaWG Kernel Module

For AmneziaWG support, install the kernel module from [amnezia-vpn/amneziawg-linux-kernel-module](https://github.com/amnezia-vpn/amneziawg-linux-kernel-module).

### Installation

1. Clone the repository:

```bash
git clone https://github.com/NOXCIS/Wiregate.git
cd Wiregate
```

2. Install the Rust toolchain (1.90 or newer) and the Dioxus CLI:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo install dioxus-cli --version 0.7.10 --locked
rustup target add wasm32-unknown-unknown
```

3. Build the web dashboard and server:

```bash
# Compiles the Dioxus/WASM client and publishes it to Src/static/app/dist
bash scripts/build-web.sh

# Builds every server/helper binary in release mode
cd Src/rust
cargo build --release
```

`wiregate-server` and the helper binaries are in `Src/rust/target/release/`.
Copy them, `Src/wiregate.sh`, `Src/sbin/`, `Src/static/locale/`, and
`Src/static/app/dist/` into your install root (for example `/WireGate`), then run:

```bash
sudo ./wiregate.sh start
```

For local development, run the server directly with TLS disabled:

```bash
cd Src/rust
mkdir -p dev-data/wireguard
sudo -E env CONFIGURATION_PATH="$PWD/dev-data" WGD_CONF_PATH="$PWD/dev-data/wireguard" \
  ./target/release/wiregate-server \
  --no-tls \
  --dist-dir ../../Src/static/app/dist \
  --static-dir ../../Src/static
```

The server prints the listen address at startup (default `6060` without the
container's port mapping).

**Desktop client**: build a native installer for the current OS with
`bash scripts/build-desktop-installer.sh`. See [DESKTOP.md](DESKTOP.md) for
platform prerequisites and release artifacts.

**Frontend-only rebuild**: `bash scripts/build-web.sh` rebuilds the shared
Dioxus UI. No Node, pnpm, or Corepack installation is required.

---

## Non-Root Container

WireGate runs as the unprivileged `wiregate` user (UID 1001) with `tini` as PID 1.
`Src/wiregate.sh` prepares ownership and network state, then starts
`wiregate-server` directly. No Python packaging variants exist in 3.0.

### Dockerfile Options

| Dockerfile | Purpose |
|------------|---------|
| `Dockerfile.nonroot` | **Canonical production image** — builds the Dioxus SPA and Rust binaries, copies them into a minimal non-root runtime |
| `Dockerfile` | Alias with the same build for tooling that expects the default filename |

The final image contains the server, native helpers, SPA, locales, and license
files. It contains no Python interpreter, pip, Node, or package manager.

### Building Non-Root Images

```bash
DOCKER_BUILDKIT=1 docker build -f Dockerfile.nonroot -t wiregate:latest .
```

Docker Compose uses the same definition by default.

### Running Non-Root Container

The container still requires certain capabilities:

```yaml
services:
  wiregate:
    image: wiregate:latest
    cap_add:
      - NET_ADMIN
      - SYS_MODULE
    devices:
      - /dev/net/tun:/dev/net/tun
    healthcheck:
      test: ["CMD", "/WireGate/healthcheck", "--dashboard"]
      interval: 30s
      timeout: 10s
      retries: 3
    # ... rest of configuration
```

### Security Benefits

- Reduced attack surface (non-root runtime user)
- Principle of least privilege via scoped sudo helpers
- Digest-pinned base images and dependency lockfiles
- No interpreter/runtime package manager in the final image
- Compliance with policies prohibiting root containers

See [SECURITY.md](../SECURITY.md) for the container hardening trust model, sudo helper inventory, and supply-chain notes.

---

## Integration Testing

After deployment, validate the stack with the live-container test harness:

```bash
# Full API suite (brings up compose stack, runs all test_*.sh suites)
bash scripts/tests/run_all_tests.sh

# Single suite against an already-running stack
NO_LIFECYCLE=1 bash scripts/tests/test_peers.sh

# Real WireGuard tunnels via the client sidecar
bash scripts/multi_client_test.sh

# Tear down test overlay
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v
```

See [Test Harness Guide](TEST_RIG.md) for the complete script reference, mesh profile, and environment variables.

Optional performance benchmarks (`scripts/benchmark/`) and the 20-node mesh stress suite (`scripts/tests/test_mesh_stress.sh`) run against the same compose overlay.

**Multi-worker note:** `UVICORN_WORKERS` greater than `1` requires Redis — see [Configuration Guide](CONFIGURATION.md#server-settings). For mesh across hosts, set `MESH_PEER_ENDPOINT` to each node's reachable address.

---

## Post-Installation

### 1. Access the Dashboard

After starting WireGate:

- **Direct access**: `https://your-server-ip:8443`
- **Via VPN (Admin zone)**: `https://wire.gate/`

### 2. Initial Configuration

1. Log in with your configured credentials (default: admin/admin)
2. Create your first WireGuard configuration
3. Add peers to the appropriate zones
4. Download the master configuration for admin access

### 3. Verify Health

Check container health:

```bash
docker compose ps
docker compose logs wiregate
```

Check health endpoint:

```bash
curl -k https://localhost:8443/api/health
```

### 4. Backup Configuration

WireGate automatically stores configurations in Docker volumes. For manual backup:

```bash
docker compose exec wiregate tar -czf /tmp/backup.tar.gz /etc/wireguard /WireGate/db
docker compose cp wiregate:/tmp/backup.tar.gz ./backup.tar.gz
```

---

## Troubleshooting

### Container Won't Start

1. Check logs: `docker compose logs wiregate`
2. Verify capabilities: Container needs `NET_ADMIN` and `SYS_MODULE`
3. Check TUN device: Ensure `/dev/net/tun` exists and is accessible

### WireGuard Interface Creation Fails

1. Load WireGuard module: `sudo modprobe wireguard`
2. Check kernel support: `lsmod | grep wireguard`
3. Verify TUN device permissions

### Database Connection Issues (Scale Mode)

1. Check PostgreSQL is healthy: `docker compose ps postgres`
2. Check Redis is healthy: `docker compose ps redis`
3. Verify credentials in `.env` file

### DNS Not Working

1. Verify DNS container is running
2. Check DNS IP in `WGD_DNS` environment variable
3. Test DNS from container: `docker compose exec wiregate nslookup google.com 10.2.0.100`

For more troubleshooting tips, see [TROUBLESHOOTING.md](TROUBLESHOOTING.md) if available, or open an issue on GitHub.
