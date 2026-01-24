# Dockerfile.nonroot - Non-Root User Support

This Dockerfile is a variant of the main Dockerfile that runs the WireGate container as a non-root user (`wiregate`, UID 1001) for improved security.

## Key Differences from Main Dockerfile

1. **Non-Root User**: Container runs as `wiregate` user (UID 1001) instead of root
2. **Sudo Configuration**: Configured sudo to allow specific WireGuard and network commands without password
3. **Device Permissions**: `/dev/net/tun` is created with 666 permissions for non-root access
4. **File Ownership**: Application files are owned by `wiregate` user

## Security Benefits

- **Reduced Attack Surface**: If the container is compromised, attacker has limited privileges
- **Principle of Least Privilege**: Only specific commands can be executed with elevated privileges
- **Compliance**: Meets security requirements for environments that prohibit root containers

## Building the Image

```bash
# Build using the non-root Dockerfile
docker build -f Dockerfile.nonroot -t wiregate:nonroot .

# Or with build args
docker build -f Dockerfile.nonroot \
  --build-arg DASHBOARD_MODE=production \
  -t wiregate:nonroot .
```

## Running the Container

The container still requires certain capabilities for WireGuard to function:

```bash
docker run -d \
  --name wiregate \
  --cap-add=NET_ADMIN \
  --cap-add=SYS_MODULE \
  --device=/dev/net/tun \
  -p 44333:44333/udp \
  -p 80:80/tcp \
  -p 443:443/tcp \
  -v wireguard-config:/etc/wireguard \
  wiregate:nonroot
```

### Docker Compose Example

```yaml
version: '3.8'

services:
  wiregate:
    build:
      context: .
      dockerfile: Dockerfile.nonroot
    image: wiregate:nonroot
    container_name: wiregate
    cap_add:
      - NET_ADMIN
      - SYS_MODULE
    devices:
      - /dev/net/tun
    ports:
      - "44333:44333/udp"
      - "80:80/tcp"
      - "443:443/tcp"
    volumes:
      - wireguard-config:/etc/wireguard
      - wiregate-data:/WireGate/db
      - wiregate-logs:/WireGate/log
    environment:
      - TZ=UTC
      - WGD_CONF_PATH=/etc/wireguard
    restart: unless-stopped
    # Note: user directive is set in Dockerfile, but can be overridden
    # user: "1001:1001"  # Optional explicit override

volumes:
  wireguard-config:
  wiregate-data:
  wiregate-logs:
```

## Sudo Configuration

The `wiregate` user can execute the following commands without password via sudo:

- `/usr/bin/wg` - WireGuard configuration
- `/usr/bin/wg-quick` - WireGuard interface management
- `/usr/bin/awg` - AmneziaWG configuration
- `/usr/bin/awg-quick` - AmneziaWG interface management
- `/sbin/ip` - IP routing and interface management
- `/sbin/iptables` - IPv4 firewall rules
- `/sbin/ip6tables` - IPv6 firewall rules
- `/sbin/iptables-restore` - Restore iptables rules
- `/sbin/ip6tables-restore` - Restore ip6tables rules
- `/sbin/modprobe` - Load kernel modules
- `/sbin/lsmod` - List kernel modules
- `/sbin/tc` - Traffic control
- Specific `chown` commands for Tor directories
- Directory creation and symlink operations for AmneziaWG

## Required Capabilities

The container must be run with these Linux capabilities:

- `NET_ADMIN`: Required for network interface management (WireGuard, iptables)
- `SYS_MODULE`: Required for loading kernel modules (WireGuard kernel module)

## Device Access

The container requires access to:

- `/dev/net/tun`: TUN/TAP device for VPN interfaces (created with 666 permissions)

## Overriding User

If you need to run as root (for debugging or compatibility), you can override:

```bash
docker run --user root ...
```

Or in docker-compose.yml:
```yaml
user: "0:0"  # root
```

## Troubleshooting

### WireGuard Interface Creation Fails

If you see errors about interface creation, ensure:
1. Container has `NET_ADMIN` capability
2. `/dev/net/tun` device is accessible
3. Sudo is working: `docker exec wiregate sudo -l`

### Permission Denied Errors

If you see permission errors:
1. Check file ownership: `docker exec wiregate ls -la /WireGate`
2. Verify user: `docker exec wiregate id`
3. Check sudoers: `docker exec wiregate sudo cat /etc/sudoers.d/wiregate`

### Testing Sudo Access

```bash
# Test sudo configuration
docker exec wiregate sudo -l

# Test WireGuard command
docker exec wiregate sudo wg --version

# Test interface creation (requires NET_ADMIN capability)
docker exec --cap-add=NET_ADMIN wiregate sudo ip link add test0 type wireguard
```

## Migration from Root Container

If migrating from the root container:

1. Ensure volume permissions allow `wiregate` user (UID 1001) to read/write
2. Update docker-compose.yml to use `Dockerfile.nonroot`
3. Test WireGuard operations after migration
4. Monitor logs for any permission-related errors

## Notes

- The `tor` user (UID 1000) is still created for Tor processes
- The `wiregate` user (UID 1001) runs the main application
- All privileged operations go through sudo with command whitelisting
- The restricted_shell.sh still provides additional security for command execution

