---
id: WG-BUG-007
severity: high
labels: [bug, amneziawg, docker, networking]
component: Src/sbin/wg-quick-up.sh
---

# WG-BUG-007: AmneziaWG bring-up segfaults on I1–I5; kernel module never loaded at startup

## Summary

With `AMNEZIA_WG=true`, zone interfaces (`ADMINS`, `MEMBERS`, `GUESTS`, `LANP2P`)
fail to come up. `wg-quick-up.sh` falls through to direct setup, then
`awg setconf` **segfaults** when the config contains AmneziaWG 1.5/2.0 CPS
parameters (`I1`–`I5`). If the host kernel module is not already loaded,
bring-up also starts `amneziawg-go`, which likewise crashes — leaving
interfaces down and the VPN unusable.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- Image: local `Dockerfile.nonroot` build (`wiregate:local`)
- `.env`: `AMNEZIA_WG=true`, `DASHBOARD_TYPE=scale`
- Host: Ubuntu 22.04.5 LTS, kernel `6.8.0-1060-aws` (DKMS
  `amneziawg/1.0.0` installed from [amnezia-vpn/amneziawg-linux-kernel-module](https://github.com/amnezia-vpn/amneziawg-linux-kernel-module)
  / `ppa:amnezia/ppa`)
- Container tools (from `noxcis/awg-bins:latest`):

  ```text
  amneziawg-tools v1.0.20210914 - https://amnezia.org
  /usr/bin/awg          (musl)
  /usr/bin/amneziawg-go
  ```

  Host PPA tools (for comparison): `amneziawg-tools v1.0.20260618-2` (glibc)
  — cannot run inside the musl image.

## Steps to reproduce

1. Install the AmneziaWG kernel module on the host (or deliberately leave it
   unloaded for the userspace path).
2. Deploy with `AMNEZIA_WG=true` and zone configs that include CPS lines, e.g.:

   ```ini
   [Interface]
   … Jc / Jmin / Jmax / S1 / S2 / H1–H4 …
   I1 = <b 0x…>   # ~1–2 KiB tagged junk
   I2 = <b 0x…>
   I3 = <b 0x…>
   ```

3. Start or restart the stack and toggle a configuration up, or inspect the
   interface startup log:

   ```bash
   docker compose up -d
   docker exec wiregate sh -c 'ls -t /WireGate/log/interface_startup_log_* | head -1 | xargs cat'
   ```

4. Optionally reproduce `awg setconf` alone (kernel module loaded, interface
   created):

   ```bash
   docker exec -u root wiregate sh -c '
     ip link del ADMINS 2>/dev/null; ip link add ADMINS type amneziawg
     cd /etc/amnezia/amneziawg && awg-quick strip ADMINS > /tmp/a.strip
     awg setconf ADMINS /tmp/a.strip   # → Segmentation fault
   '
   ```

## Current behavior

Startup log (abridged):

```text
wg-quick-up.sh: awg-quick failed, using direct setup ([#] ip link add ADMINS type amneziawg)
[*] Bringing up ADMINS via direct setup
wg-quick-up.sh: kernel amneziawg unavailable, starting amneziawg-go userspace
Segmentation fault (core dumped)
wg-quick-up.sh: awg setconf failed after direct setup
```

(When the module *is* already loaded, the `amneziawg-go` line may be absent,
but `awg setconf` with `I1`–`I5` still segfaults.)

Configs are often mode `775` / world-readable, which also triggers:

```text
Warning: `/etc/wireguard/ADMINS.conf' is world accessible
```

That warning alone matches the fallback grep in `wg-quick-up.sh` and forces
the direct-setup path even when `awg-quick` would otherwise succeed.

## Expected behavior

- With the host `amneziawg` module available (`SYS_MODULE` + `/lib/modules`
  mount), WireGate should `modprobe amneziawg` at startup and bring interfaces
  up via kernel AmneziaWG.
- `awg setconf` must accept the CPS `I1`–`I5` values the dashboard generates
  (or refuse them with a clear error — never SIGSEGV).
- Userspace fallback (`amneziawg-go`) should only run when the kernel module
  is truly unavailable, and must not crash on the same configs.

## Root cause (two cooperating defects)

### 1. Stale / broken `noxcis/awg-bins` tools

`Dockerfile.nonroot` copies:

```dockerfile
COPY --from=noxcis/awg-bins:latest /amneziawg-go /awg /awg-quick /usr/bin/
```

The baked `awg` reports **v1.0.20210914** and **segfaults** when applying
large tagged CPS blobs (`I1`/`I2` ≈ 1200 payload bytes each). Upstream
amneziawg-tools has had multiple CPS / `I1`–`I5` regressions and format
issues ([amneziawg-tools#35](https://github.com/amnezia-vpn/amneziawg-tools/issues/35),
[#40](https://github.com/amnezia-vpn/amneziawg-tools/issues/40)).

Confirmed locally:

| Config to `awg setconf` | Result (container `awg`) |
|-------------------------|--------------------------|
| Full strip (with `I1`–`I5`) | `Segmentation fault` (exit 139) |
| Same strip with `I1`–`I5` removed | success; `awg show` works |

`fit_awg_cps_in_configs` / `CPS_MAX_PAYLOAD_BYTES=1200` in `wiregate.sh` only
truncates size — it does **not** avoid the segfault on tagged CPS.

### 2. Kernel module never loaded at startup

Sudoers already allows `modprobe amneziawg`, and comments mention it, but
`run_pre_install_setup` only loads `sch_hfsc`:

```1635:1645:Src/wiregate.sh
    # Load HFSC module at container startup and verify.  modprobe is
    # privileged; the sudoers entry grants modprobe specifically for
    # sch_hfsc / amneziawg / wireguard.  lsmod and grep are unprivileged.
    sudo /sbin/modprobe sch_hfsc || true
    if lsmod | grep -q sch_hfsc; then
        echo "[TRAFFIC] sch_hfsc module loaded successfully"
    else
        echo "[TRAFFIC] WARNING: Failed to load sch_hfsc module, Kernel may not support it"
    fi
```

When `ip link add … type amneziawg` fails, `wg-quick-up.sh` treats **any**
failure (including “module not loaded yet”) as “kernel unavailable” and
starts `amneziawg-go`, which then crashes:

```104:111:Src/sbin/wg-quick-up.sh
    if [ "$variant" = "awg" ]; then
        if ! ip link add dev "$iface" type amneziawg 2>/dev/null; then
            if command -v /usr/bin/amneziawg-go >/dev/null 2>&1; then
                printf '%s: kernel amneziawg unavailable, starting amneziawg-go userspace\n' \
                    "$(basename "$0")" >&2
                /usr/bin/amneziawg-go "$iface" >/dev/null 2>&1 &
```

Direct-setup `setconf` then dies on the same `I1`–`I5` payloads:

```133:140:Src/sbin/wg-quick-up.sh
    setconf_file="/tmp/wg-setconf-${iface}.$$"
    trap 'rm -f "$setconf_file"' EXIT INT HUP TERM
    write_setconf_file "$setconf_file"
    if ! "$WG_CMD" setconf "$iface" "$setconf_file"; then
        printf '%s: %s setconf failed after direct setup\n' "$(basename "$0")" "$WG_CMD" >&2
        exit 1
    fi
```

## Suggested fix

1. **Rebuild / pin a current musl `awg` + `awg-quick` + `amneziawg-go`** in
   `noxcis/awg-bins` (or `docker/Dockerfile.awg.debian`) from a known-good
   amneziawg-tools commit that handles `I1`–`I5` CPS tags. Pin by digest in
   `Dockerfile.nonroot` (see SECURITY.md residual-risk note).
2. **`modprobe amneziawg` when `AMNEZIA_WG=true`** in `run_pre_install_setup`
   (alongside `sch_hfsc`), and document host install of the DKMS module
   ([INSTALLATION.md](../INSTALLATION.md) already links the kernel module repo).
3. **Harden `wg-quick-up.sh`:**
   - Attempt `modprobe amneziawg` before declaring “kernel unavailable”.
   - On `awg setconf` failure / SIGSEGV, retry once with `I1`–`I5` stripped
     and log a clear warning (preserves Jc/S/H obfuscation).
   - Do not treat the `world accessible` warning alone as a hard
     awg-quick failure trigger without checking exit status / iface state
     (or fix config modes to `600` earlier).
4. Ensure `chmod-conf-path.sh` / startup always leave `*.conf` as `600` so
   awg-quick does not emit the world-accessible warning.

## Workaround

1. Host: install and load the kernel module; persist across reboot:

   ```bash
   sudo apt-get install -y amneziawg   # or DKMS from the Amnezia PPA
   sudo modprobe amneziawg
   echo amneziawg | sudo tee /etc/modules-load.d/amneziawg.conf
   ```

2. Strip server-side CPS lines (tunnel still works with Jc/S/H):

   ```bash
   docker exec -u root wiregate sh -c '
     for f in /etc/wireguard/*.conf; do
       awk "!/^[[:space:]]*I[1-5][[:space:]]*=/" "$f" > "$f.tmp" && mv "$f.tmp" "$f"
       chmod 600 "$f"
     done
   '
   ```

3. Recreate / bring interfaces up (dashboard toggle or
   `wg-quick-up.sh awg <iface>` as root).

**Tradeoff:** without `I1`–`I5`, DPI evasion is weaker until `awg-bins` is
rebuilt. Do not bind-mount host glibc `awg` into the musl container — the
dynamic linker will fail (`not found`).
