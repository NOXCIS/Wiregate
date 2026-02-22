# Distroless WireGuard Images (Reusing WireGate Dockerfile Patterns)

The main image is built with **Dockerfile.nonroot.Nuitka**, which uses a **scratch-based, BusyBox-free** minimal base and copies only required binaries and libraries. You can reuse the same patterns to build **distroless WireGuard** images (sidecars, gateways, or bases for other apps).

## Reusable Building Blocks (from Dockerfile.nonroot.Nuitka)

| Stage / idea | Purpose |
|--------------|--------|
| **utils_extractor** | Alpine with `coreutils` + `util-linux`; copy only `mkdir`, `chmod`, `echo`, `mknod` into scratch. |
| **minimal-base** | `FROM scratch` + `/bin/sh`, musl libs, `/etc/passwd`/`group`, minimal dirs. No BusyBox. |
| **bedrock** | minimal-base + device nodes: `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom`, **`/dev/net/tun`** (required for WG). |
| **runtime-deps** | Alpine with `wireguard-tools`, `iproute2`, `iptables`; final stage **copies only** the bins/libs you need (no apk, no shell bloat). |

## What You Need for “Just WireGuard”

- **Binaries**: `wg`, `wg-quick`, `ip`, `iptables`, `ip6tables`, `iptables-restore`, `ip6tables-restore`, `modprobe`, `lsmod`, `tc`.
- **Libraries**: musl, `libmnl`, `libnftnl`, `libreadline`, `libncursesw`, `libxtables` (+ `xtables/` dir), `libz`, `libseccomp`, `libcap`, `libelf`.
- **Devices**: `/dev/net/tun` with permissions that allow your run user (e.g. `chmod 666` or capability `CAP_NET_ADMIN` + device cgroup).
- **Config**: Mount `/etc/wireguard` (or your chosen path) with `wg0.conf` etc.

## Example: Standalone Distroless WireGuard Dockerfile

A minimal example that reuses the scratch → minimal-base → bedrock → copy-from-deps pattern lives in the **docker-wireguard** repo (sibling to wiregate-server):

- **`docker-wireguard/Dockerfile.wireguard`**

Build from the **docker-wireguard** root:

```bash
cd docker-wireguard && docker build -f Dockerfile.wireguard -t distroless-wireguard .
```

That image:

- Uses the same Alpine digest; self-contained (no dependency on wiregate-server).
- Has **no package manager**, no apt/apk, only the WireGuard-related binaries and their libs.
- Includes `/bin/sh` so you can use a small entrypoint script; for a **truly** distroless image (no shell), change the Dockerfile to drop the shell and set e.g. `ENTRYPOINT ["/usr/bin/wg-quick","up","wg0"]`.

## Using This Pattern Elsewhere

1. **Copy** `docker-wireguard/Dockerfile.wireguard` (and optionally the **minimal-base / bedrock** stages from **Dockerfile.nonroot.Nuitka**).
2. **wireguard-deps** stage: install only `wireguard-tools`, `iproute2`, `iptables`, `ip6tables` in Alpine (digest-pinned).
3. **Final stage**: `FROM bedrock` (or your own scratch-based stage with `/dev/net/tun`), then `COPY --from=wireguard-deps` only the bins and libs you need.
4. **Non-root**: Add a user in minimal-base (e.g. `wiregate:x:1001:1001::/etc/wireguard:/bin/false`) and run as that user; for `wg`/`wg-quick` you’ll need either `CAP_NET_ADMIN` + device access or `sudo` with a tight sudoers whitelist (as in the main WireGate Dockerfile).

This gives you small, auditable, distroless-style WireGuard images built from the same “hardcore” patterns as the main WireGate image.

## Compatibility with standard WireGuard container images

The example image and **docker-wireguard/docker-compose.yml** are designed to **compete with** and **drop-in replace** common WireGuard base images:

| Image | Compatibility |
|-------|----------------|
| **procustodibus/wireguard** | Same contract: volume `/etc/wireguard`, `NET_ADMIN`, port `51820/udp`, optional `net.ipv4.conf.all.src_valid_mark=1`. Entrypoint starts all `*.conf` in that directory (alphabetically). |
| **linuxserver/wireguard** | Same caps, ports, sysctls. They use `/config` with `wg_confs` subdir; map that to `/etc/wireguard` (e.g. `-v /path/to/config/wg_confs:/etc/wireguard`). For PUID/PGID-style volume ownership, run with `--user PUID:PGID` and chown the host directory accordingly. |

Use the same `docker run` / compose flags you would for Procustodibus or LinuxServer; the distroless image is smaller and has no package manager or shell beyond what’s needed for the entrypoint.
