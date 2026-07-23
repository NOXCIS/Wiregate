---
id: WG-BUG-006
severity: low
labels: [bug, docker, nonroot, permissions]
component: entrypoint / volume mounts
---

# WG-BUG-006: Bind-mounted `configs/*` permission races for non-root UID 1001

## Summary

The non-root image runs as `wiregate` (UID **1001**, GID 1001, also in group
`tor`). Host bind mounts under `./configs/` are often owned by the deploying
user (e.g. `1000`/`ubuntu`) or root. Startup then logs permission failures
when rewriting configs (dnscrypt `sed`, Tor publish, etc.).

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- Image: `Dockerfile.nonroot` → user `wiregate` uid=1001
- Compose mounts: `./configs/tor`, `./configs/dnscrypt`, `./configs/logs`, …

## Steps to reproduce

1. Clone repo as a normal user; leave `configs/tor` empty or root/ubuntu-owned.
2. `docker compose up -d` with non-root image.
3. Observe logs similar to:

   ```text
   sed: couldn't open temporary file ./dnscrypt/sedXXXXXX: Permission denied
   [WIREGATE] Fixing permissions for non-root user...
   [warn] Unable to open configuration file "/etc/tor/torrc".
   ```

## Current behavior

- Entrypoint attempts “Fixing permissions for non-root user…” but cannot
  chown host-owned bind mounts without root/CAP_CHOWN in the right namespace.
- Tor publish / dnscrypt edits fail until an operator manually fixes ownership
  (or writes files via a privileged helper container).

## Expected behavior

Either:

- Document required host ownership (`chown -R 1001:1001 configs/…`) in
  INSTALLATION.md, **or**
- Ship an init container / entrypoint that fails fast with a clear message, **or**
- Keep mutable state only in named Docker volumes owned by the image user.

## Suggested fix

- Add an install checklist: `mkdir -p configs/{tor,logs,ssl,master-key,dnscrypt} && chown -R 1001:1001 configs`
- Prefer named volumes for writable paths; bind-mount only read-only examples.
- Ensure Tor staging (`/WireGate/tor`) vs `/etc/tor` publish path is documented
  when bind mounts are empty.

## Workaround

```bash
docker run --rm -v "$PWD/configs:/c" alpine:3.20 \
  sh -c 'chown -R 1001:1001 /c && chmod -R u+rwX /c'
```
