# WireGate Configuration Reference

This document provides a complete reference for all WireGate configuration options.

## Table of Contents

- [Configuration Methods](#configuration-methods)
- [Server Settings](#server-settings)
- [Dashboard Security Settings](#dashboard-security-settings)
- [Database Settings](#database-settings)
- [WireGuard Dashboard Settings](#wireguard-dashboard-settings)
- [Tor Settings](#tor-settings)
- [DNS Settings](#dns-settings)
- [SSL/TLS Settings](#ssltls-settings)
- [Mesh Settings](#mesh-settings)
- [Example Configurations](#example-configurations)

---

## Configuration Methods

WireGate can be configured using:

1. **Environment Variables** - Set in `docker-compose.yml` or `.env` file
2. **Environment File** - Create a `.env` file and reference with `env_file:`
3. **Docker Secrets** - For sensitive values in Docker Swarm

### Using .env File

Create a `.env` file in the same directory as your `docker-compose.yml`:

```bash
# .env
WGD_USER=admin
WGD_PASS=secure_password
WGD_REMOTE_ENDPOINT=vpn.example.com
```

Reference in docker-compose.yml:

```yaml
services:
  wiregate:
    env_file:
      - ./.env
```

---

## Server Settings

Settings for the Uvicorn ASGI server.

| Variable | Description | Default | Values |
|----------|-------------|---------|--------|
| `UVICORN_WORKERS` | Number of worker processes | `1` | Integer |
| `UVICORN_LOG_LEVEL` | Server log verbosity | `INFO` | `DEBUG`, `INFO`, `WARNING`, `ERROR`, `CRITICAL` |

When `UVICORN_WORKERS` is greater than `1`, Redis must be reachable. WorkerCoordination uses Redis pub/sub to invalidate configuration caches and broadcast WebSocket events across workers. Without Redis, startup falls back to a single worker.

### Example

```yaml
environment:
  - UVICORN_WORKERS=2
  - UVICORN_LOG_LEVEL=INFO
  - REDIS_HOST=redis
  - REDIS_PORT=6379
```

---

## Dashboard Security Settings

Security and session configuration.

| Variable | Description | Default | Values |
|----------|-------------|---------|--------|
| `DASHBOARD_MODE` | Run mode | `production` | `development`, `production` |
| `DASHBOARD_TYPE` | Database backend | `simple` | `simple` (SQLite), `scale` (PostgreSQL+Redis) |
| `ALLOWED_ORIGINS` | CORS allowed origins | `*` | Comma-separated URLs or `*` |
| `MAX_REQUEST_SIZE` | Maximum request body size | `16777216` | Bytes (16MB default) |
| `RATE_LIMIT_REQUESTS` | Max requests per window | `100` | Integer |
| `RATE_LIMIT_WINDOW` | Rate limit window | `60` | Seconds |
| `BRUTE_FORCE_MAX_ATTEMPTS` | Max failed login attempts | `5` | Integer |
| `BRUTE_FORCE_LOCKOUT_TIME` | Lockout duration after max attempts | `900` | Seconds (15 min default) |
| `SESSION_TIMEOUT` | Session expiration time | `3600` | Seconds (1 hour default) |
| `SECURE_SESSION` | Use secure cookies (HTTPS) | `true` | `true`, `false` |

### Dashboard Modes

- **`development`**: API docs exposed (`/api/docs`), detailed error messages, human-readable logs, console statements kept in frontend
- **`production`**: API docs hidden, generic error messages, JSON-structured logs, console statements stripped from frontend build

### Database Types

- **`simple`**: SQLite database, suitable for single-instance deployments
- **`scale`**: PostgreSQL + Redis, suitable for high-availability and clustered deployments

### Example

```yaml
environment:
  - DASHBOARD_MODE=production
  - DASHBOARD_TYPE=scale
  - RATE_LIMIT_REQUESTS=50
  - SESSION_TIMEOUT=7200
```

---

## Database Settings

### Redis Settings (Scale Mode)

Required when `DASHBOARD_TYPE=scale`.

| Variable | Description | Default |
|----------|-------------|---------|
| `REDIS_HOST` | Redis server hostname | `redis` |
| `REDIS_PORT` | Redis server port | `6379` |
| `REDIS_DB` | Redis database number | `0` |
| `REDIS_PASSWORD` | Redis authentication password | - |

### PostgreSQL Settings (Scale Mode)

Required when `DASHBOARD_TYPE=scale`.

| Variable | Description | Default |
|----------|-------------|---------|
| `POSTGRES_HOST` | PostgreSQL server hostname | `postgres` |
| `POSTGRES_PORT` | PostgreSQL server port | `5432` |
| `POSTGRES_DB` | Database name | `wiregate` |
| `POSTGRES_USER` | Database username | `wiregate_user` |
| `POSTGRES_PASSWORD` | Database password | - |
| `POSTGRES_SSL_MODE` | SSL connection mode | `disable` |
| `POSTGRES_INITDB_ARGS` | PostgreSQL init arguments | `--encoding=UTF8 --locale=C` |

### PostgreSQL SSL Modes

- `disable` - No SSL
- `allow` - Try SSL, fallback to non-SSL
- `prefer` - Try SSL, fallback to non-SSL (default for libpq)
- `require` - Require SSL
- `verify-ca` - Require SSL and verify CA
- `verify-full` - Require SSL and verify CA + hostname

### Example

```yaml
environment:
  - DASHBOARD_TYPE=scale
  - REDIS_HOST=redis
  - REDIS_PORT=6379
  - REDIS_PASSWORD=your_secure_redis_password
  - POSTGRES_HOST=postgres
  - POSTGRES_PORT=5432
  - POSTGRES_DB=wiregate
  - POSTGRES_USER=wiregate_user
  - POSTGRES_PASSWORD=your_secure_postgres_password
  - POSTGRES_SSL_MODE=prefer
```

---

## WireGuard Dashboard Settings

Core WireGate configuration options.

| Variable | Description | Default | Required |
|----------|-------------|---------|----------|
| `WGDCONF_PATH` | WireGuard config directory | `/etc/wireguard` | No |
| `WGD_APP_PREFIX` | URL prefix for all routes | `` (empty) | No |
| `AMNEZIA_WG` | Enable AmneziaWG obfuscation | `false` | No |
| `TZ` | Container timezone | `UTC` | No |
| `WGD_WELCOME_SESSION` | Show welcome/setup on first login | `false` | No |
| `WGD_AUTH_REQ` | Require authentication | `true` | No |
| `WGD_USER` | Admin username | `admin` | No |
| `WGD_PASS` | Admin password | `admin` | Yes (change!) |
| `WGD_REMOTE_ENDPOINT` | Public IP or domain for peer configs | - | **Yes** |
| `WGD_REMOTE_ENDPOINT_PORT` | Dashboard HTTPS listen port (container-side); must match the published container port in compose/k8s | `6060` | No |
| `WGD_PEER_ENDPOINT_ALLOWED_IP` | Allowed IPs for peers | `0.0.0.0/0, ::/0` | No |
| `WGD_KEEP_ALIVE` | Persistent keepalive interval | `21` | No |
| `WGD_MTU` | Interface MTU | `1420` | No |
| `WGD_PORT_RANGE_STARTPORT` | Starting port for WG interfaces | `4430` | No |

### App Prefix

Use `WGD_APP_PREFIX` to host WireGate under a subpath:

```yaml
environment:
  - WGD_APP_PREFIX=/wiregate
```

This exposes endpoints at `/wiregate/api/...` instead of `/api/...`.

### AmneziaWG

When `AMNEZIA_WG=true`:
- Uses AmneziaWG instead of standard WireGuard
- Provides traffic obfuscation to bypass DPI
- Requires AmneziaWG binaries (included in container)
- Optional: Install `amneziawg-go` kernel module on host for better performance

### Example

```yaml
environment:
  - AMNEZIA_WG=true
  - TZ=America/New_York
  - WGD_AUTH_REQ=true
  - WGD_USER=admin
  - WGD_PASS=super_secure_password
  - WGD_REMOTE_ENDPOINT=vpn.example.com
  - WGD_REMOTE_ENDPOINT_PORT=6060
  - WGD_PEER_ENDPOINT_ALLOWED_IP=0.0.0.0/0, ::/0
  - WGD_KEEP_ALIVE=25
  - WGD_MTU=1400
  - WGD_PORT_RANGE_STARTPORT=51820
```

---

## Tor Settings

Configure Tor proxy and transport plugins.

| Variable | Description | Default | Values |
|----------|-------------|---------|--------|
| `WGD_TOR_PROXY` | Enable Tor exit proxy | `false` | `true`, `false` |
| `WGD_TOR_PLUGIN` | Pluggable transport | `snowflake` | `snowflake`, `webtunnel`, `obfs4` |
| `WGD_TOR_BRIDGES` | Use Tor bridges | `false` | `true`, `false` |
| `WGD_TOR_EXIT_NODES` | Exit node country codes | - | e.g., `{us},{ch},{gb}` |
| `WGD_TOR_DNS_EXIT_NODES` | DNS exit node countries | - | e.g., `{us}` |
| `WGD_TOR_DNSCRYPT` | Route DNSCrypt through Tor | `false` | `true`, `false` |

### Tor Plugins

- **`snowflake`**: Uses WebRTC for censorship circumvention
- **`webtunnel`**: Tunnels through HTTPS connections
- **`obfs4`**: Obfuscates traffic to look like random data

### Exit Nodes

Specify country codes in curly braces:
- Single country: `{us}`
- Multiple countries: `{us},{ch},{gb},{de}`

See [Tor Country Codes](https://sccmrookie.blogspot.com/2016/03/tor-country-codes-list.html) for the full list.

### Example

```yaml
environment:
  - WGD_TOR_PROXY=true
  - WGD_TOR_PLUGIN=snowflake
  - WGD_TOR_BRIDGES=true
  - WGD_TOR_EXIT_NODES={ch},{de}
  - WGD_TOR_DNS_EXIT_NODES={us}
```

For detailed Tor configuration, see [Tor Setup Guide](TOR_SETUP.md).

---

## DNS Settings

Configure DNS servers for WireGuard peers.

| Variable | Description | Default |
|----------|-------------|---------|
| `WGD_DNS` | DNS server for peer configurations | `1.1.1.1` |
| `WGD_IPTABLES_DNS` | DNS server for iptables rules | `1.1.1.1` |

### DNS Configuration Scenarios

**1. External DNS (Cloudflare/Google):**
```yaml
environment:
  - WGD_DNS=1.1.1.1
  - WGD_IPTABLES_DNS=1.1.1.1
```

**2. AdGuard/Pi-hole in Docker network:**
```yaml
environment:
  - WGD_DNS=10.2.0.100
  - WGD_IPTABLES_DNS=10.2.0.100
```

**3. Multiple DNS servers:**
```yaml
environment:
  - WGD_DNS=10.2.0.100, 1.1.1.1
  - WGD_IPTABLES_DNS=10.2.0.100
```

---

## SSL/TLS Settings

SSL is always enabled in production mode. Certificates can be provided or auto-generated.

| Variable | Description | Default |
|----------|-------------|---------|
| `SSL_CERTFILE` | Path to SSL certificate | Auto-detect |
| `SSL_KEYFILE` | Path to SSL private key | Auto-detect |

### Certificate Search Order

1. Environment variables (`SSL_CERTFILE`/`SSL_KEYFILE`)
2. Standard locations (in order):
   - `/WireGate/SSL_CERT/cert.pem` & `key.pem`
   - `./SSL_CERT/cert.pem` & `key.pem`
   - `./configs/ssl/cert.pem` & `key.pem`
   - `/etc/ssl/wiregate/cert.pem` & `key.pem`
3. Auto-generated self-signed certificates (fallback)

### Using Custom Certificates

Mount your certificates and optionally set environment variables:

```yaml
services:
  wiregate:
    volumes:
      - ./certs:/WireGate/SSL_CERT:ro
    environment:
      - SSL_CERTFILE=/WireGate/SSL_CERT/fullchain.pem
      - SSL_KEYFILE=/WireGate/SSL_CERT/privkey.pem
```

### Let's Encrypt with Certbot

```bash
# Generate certificates
certbot certonly --standalone -d vpn.example.com

# Copy to WireGate
cp /etc/letsencrypt/live/vpn.example.com/fullchain.pem ./configs/ssl/cert.pem
cp /etc/letsencrypt/live/vpn.example.com/privkey.pem ./configs/ssl/key.pem
```

---

## Cloudflare Zero Trust Tunnel Settings

Optional integration that fronts wg-tcp-tunnel (UDP-over-TCP) servers with a
Cloudflare Tunnel so peers can reach the VPN when UDP is blocked. Full setup,
token scopes, and security notes: [`Docs/CLOUDFLARE_ZERO_TRUST.md`](CLOUDFLARE_ZERO_TRUST.md).

| Variable | Description | Default |
|----------|-------------|---------|
| `CF_API_TOKEN` | API token with Cloudflare Tunnel:Edit (account) + DNS:Edit (zone) — required for API-managed tunnels | unset |
| `CF_ACCOUNT_ID` | Cloudflare account id | unset |
| `CF_ZONE_ID` | Zone (domain) public hostnames are created under | unset |
| `CF_TUNNEL_TOKEN` | Token of a pre-provisioned remote-managed tunnel (token-only mode) | unset |
| `CF_ENC_KEY` | Master key for at-rest encryption of dashboard-stored secrets (API token / tunnel tokens); any string, long + random recommended | unset |

```yaml
environment:
  - CF_API_TOKEN=your_scoped_token
  - CF_ACCOUNT_ID=your_account_id
  - CF_ZONE_ID=example.com
  - CF_ENC_KEY=long-random-string-for-secret-encryption
```

Note: the Cloudflare API token is never stored in the database and never
returned by any endpoint. Tunnel tokens are stored Fernet-encrypted
(`cloudflare_tunnels.token_enc`) with a key derived from `CF_ENC_KEY`.

---

## Example Configurations

### Minimal Standalone

```yaml
environment:
  - WGD_USER=admin
  - WGD_PASS=changeme
  - WGD_REMOTE_ENDPOINT=203.0.113.50
```

### Production with AmneziaWG

```yaml
environment:
  - DASHBOARD_MODE=production
  - DASHBOARD_TYPE=simple
  - AMNEZIA_WG=true
  - WGD_USER=admin
  - WGD_PASS=very_secure_password_here
  - WGD_REMOTE_ENDPOINT=vpn.example.com
  - WGD_REMOTE_ENDPOINT_PORT=6060
  - WGD_DNS=10.2.0.100
  - WGD_IPTABLES_DNS=10.2.0.100
  - WGD_MTU=1400
  - TZ=Europe/London
```

### High Availability (Scale Mode)

```yaml
environment:
  - DASHBOARD_MODE=production
  - DASHBOARD_TYPE=scale
  - UVICORN_WORKERS=4
  - RATE_LIMIT_REQUESTS=200
  - SESSION_TIMEOUT=7200
  - REDIS_HOST=redis-cluster
  - REDIS_PASSWORD=${REDIS_PASSWORD}
  - POSTGRES_HOST=postgres-primary
  - POSTGRES_PASSWORD=${POSTGRES_PASSWORD}
  - POSTGRES_SSL_MODE=require
  - WGD_USER=admin
  - WGD_PASS=${ADMIN_PASSWORD}
  - WGD_REMOTE_ENDPOINT=vpn.example.com
```

### Privacy-Focused with Tor

```yaml
environment:
  - AMNEZIA_WG=true
  - WGD_TOR_PROXY=true
  - WGD_TOR_PLUGIN=snowflake
  - WGD_TOR_BRIDGES=true
  - WGD_TOR_EXIT_NODES={ch},{is}
  - WGD_TOR_DNS_EXIT_NODES={ch}
  - WGD_DNS=10.2.0.100
  - WGD_USER=admin
  - WGD_PASS=${ADMIN_PASSWORD}
  - WGD_REMOTE_ENDPOINT=vpn.example.com
```

---

## Mesh Settings

| Variable | Description | Default | Values |
|----------|-------------|---------|--------|
| `MESH_PEER_ENDPOINT` | Host/IP written into mesh peer `Endpoint` fields | `127.0.0.1` | IP or hostname |

Use the default for single-host mesh (all nodes on one WireGate instance). Set to each node's reachable public IP or hostname when mesh peers span multiple hosts so WireGuard can establish tunnels after `apply_mesh`.

### Example

```yaml
environment:
  - MESH_PEER_ENDPOINT=10.2.0.5
```

---

## Environment Variable Precedence

1. Environment variables set directly in `docker-compose.yml`
2. Variables from `.env` file (referenced with `env_file:`)
3. Variables from Docker secrets
4. Default values in application

---

## Security Recommendations

1. **Always change default credentials** - Never use `admin/admin` in production
2. **Use strong passwords** - Minimum 16 characters with mixed case, numbers, symbols
3. **Enable rate limiting** - Protect against brute force attacks
4. **Use HTTPS** - Always run in production mode with valid SSL certificates
5. **Restrict CORS origins** - Set `ALLOWED_ORIGINS` to specific domains in production
6. **Use environment files** - Keep secrets out of docker-compose.yml
7. **Enable session security** - Set `SECURE_SESSION=true` with HTTPS
