# Security Policy
## Supported Versions
Versions currently being supported with security updates.

| Version | Supported          |
| ------- | ------------------ |
| orangutan-v2.0.0+ | :white_check_mark: |
| < orangutan-v2.0.0 | :x:                |

## Container Hardening (non-root images)

The `Dockerfile.nonroot` and `Dockerfile.nonroot.Nuitka` images implement
defence-in-depth around the privileged operations that a WireGuard +
Tor server inherently needs.  The design notes below document the
trust model so that operators understand both what the image protects
against and the explicit trade-offs that remain.

### Runtime user model

* The container runs as the non-root user `wiregate` (UID 1000).
* `tini` (statically linked) is PID 1; it reaps zombies (orphaned
  `tor` / `torflux` / `vanguards` grandchildren) and forwards
  `SIGTERM` / `SIGINT` to `entrypoint.sh` for clean shutdown.
* Capabilities are added selectively in `docker-compose.yml`:
  `NET_ADMIN` for WireGuard / iptables / tc, `SYS_MODULE` for
  loading the `amneziawg`, `wireguard`, and `sch_hfsc` kernel
  modules from inside the container.

### Why `no-new-privileges:true` is **not** set

The image relies on `sudo` for a narrow set of operations that the
kernel still requires root for (interface manipulation, kernel-module
loading, running Tor as the `tor` user).  Setting the Docker security
option `no-new-privileges:true` would set the `NoNewPrivs` prctl flag
on the entrypoint, which causes the kernel to refuse the setuid bit
on `/usr/bin/sudo` — every `sudo` call would then fail with
"effective uid is not 0, is /usr/bin/sudo on a file system with the
'nosuid' option set or an NFS file system without root privileges?".

We therefore *do not* set `no-new-privileges:true` and instead
constrain what `sudo` can do by listing only a small set of
inline-scoped helpers in `/etc/sudoers.d/wiregate`:

| Helper                          | Purpose                                            |
| ------------------------------- | -------------------------------------------------- |
| `ip-netlink.sh <sub> <if> [addr]`| Scoped ip addr show / flush / add; validates iface|
| `run-wg-hook.sh <path>`        | Execute hook script; validates path + sh -n        |
| `fix-permissions.sh`            | Idempotent chown/chmod of hard-coded WireGate paths|
| `fix-config-perms.sh <basename>`| Per-config fixup; basename whitelisted via regex   |
| `link-awg-config.sh <basename>` | Create `/etc/amnezia/amneziawg/<x>` symlink        |
| `kill-dashboard.sh <pid> <sig>` | Signal only allow-listed comm names; rejects PID 1 |
| `clean-tor-log.sh`              | `rm -f` hard-coded Tor circuit log                 |
| `init-tor-dirs.sh`              | Create / chown / chmod `/var/{lib,log}/tor`        |
| `chmod-conf-path.sh`            | `chmod -R 755` only inside `/etc/wireguard`        |
| `wg-quick-up.sh   <wg/awg> <if>`| Bring interface up; variant + ifname whitelisted   |
| `wg-quick-down.sh <wg/awg> <if>`| Bring interface down; same constraints             |
| `publish-tor-config.sh main\|dns`| Stage torrc atomically into `/etc/tor/`           |
| `cat-tor-config.sh main\|dns`   | Read torrc (root-owned 0600) for the dashboard     |

Every helper:

* hardcodes its target paths inside the script body,
* rejects non-matching argv with a strict regex / case statement,
* canonicalises paths with `readlink -f` before acting,
* refuses to operate on anything outside its declared prefix.

This means even if an attacker fully controls the `wiregate` user
they cannot, for example, `sudo /WireGate/sbin/fix-config-perms.sh
../../etc/shadow` — the basename regex rejects it before any
privileged syscall runs.

### Supply-chain pinning

* Base images are pinned by SHA-256 digest (`python:3.12-alpine3.23@sha256:…`,
  `node:iron-alpine3.23@sha256:…`, `alpine:3.23.2@sha256:…`).  The
  scratch-based `minimal-base` stage no longer copies its shell and
  musl/openssl runtime libraries from a floating `alpine:latest`; those
  `COPY --from=` instructions now source from the digest-pinned
  `utils_extractor` (alpine:3.23.2) stage so they cannot drift.
* Python dependencies are resolved from `Src/requirements.in` into a
  hash-pinned `Src/requirements.lock` (generated via
  `pip-compile --generate-hashes`).  The Dockerfile installs from the
  lock with `pip install --require-hashes`, so pip refuses any
  package whose downloaded sdist/wheel does not match the committed
  hash — blocking PyPI typosquats and on-path tampering even on a
  hostile mirror.
* `pnpm` is pinned via the `packageManager` field of
  `Src/static/app/package.json`, which includes a `+sha512.<hex>`
  integrity tag verified by Corepack on activation.
* Alpine APK installation uses HTTPS for the small curated mirror
  list in `scripts/select-mirror.sh`.  This complements (not
  replaces) APK's signed-index verification.
* The Rust toolchain image (`rust:1.90-alpine`) is digest-pinned in all
  four Dockerfiles.  Run `scripts/pin-rust-image.sh [tag]` to refresh
  the digest when upgrading the Rust version.
* Nuitka `--assume-yes-for-downloads` has been removed from all build
  paths.  The build toolchain (ccache, clang, gcc) comes from the
  digest-pinned Alpine base image + apk packages only.  Nuitka RUN
  lines redirect stdin from `/dev/null` as a belt-and-suspenders
  against interactive prompts.

### Cloudflare Zero Trust tunnel

* API tokens and per-route tunnel tokens are encrypted at rest with a
  Fernet key derived from `CF_ENC_KEY` (dashboard settings file mode
  0600; tunnel tokens in `cloudflare_tunnels.token_enc`).  The API
  token is never stored in the database and no endpoint returns it
  (masked `••••`).
* `cloudflared` is spawned with the tunnel token via the `TUNNEL_TOKEN`
  environment variable — never argv — so the token does not appear in
  `/proc` or process listings.
* `redact_secrets()` in
  `Src/wiregate/modules/Utilities/CloudflareTunnelManager.py` masks
  JWTs and `Authorization` / `cf-access-token` / `Bearer` material in
  log and error output before it is persisted or surfaced.
* The cloudflared binary ships in `Dockerfile.nonroot` from a
  version-pinned, SHA-256-verified download stage and runs with
  `--no-autoupdate` (supply chain, see "Known residual risks" below).
  Clients do not bundle cloudflared — the native
  `wg-tcp-tunnel --web-socket --tls` path was validated against a live
  tunnel on 2026-08-11 (see `Docs/CLOUDFLARE_ZERO_TRUST.md`).

### Known residual risks

* ~~`iptables` / `ip6tables` / `ip` / `tc` are still granted unscoped
  via sudoers~~ — **resolved**.  Bare `ip` has been replaced by the
  scoped `ip-netlink.sh` helper (see sudoers table).  Bare
  `iptables`/`ip6tables` are no longer in the wiregate sudoers
  grant; iptables rules run inside hook scripts that are executed
  as root by `run-wg-hook.sh` after path validation.  `tc` is
  invoked only by `traffic-weir` (which has its own scoped sudo
  grant).
* The `tor-bins` and `awg-bins` source images (`noxcis/tor-bins:latest`,
  `noxcis/awg-bins:latest`) are pulled by *tag*, not digest.  These
  contain binaries with elevated effective privilege at runtime and
  should be pinned by digest in CI and rebuilt from a reproducible
  source pipeline.
* `cloudflared` (Cloudflare Zero Trust tunnel, `Dockerfile.nonroot`) is
  fetched in a dedicated `cloudflared-download` stage by exact version +
  SHA-256 checksum (never a floating tag), and the manager runs it with
  `--no-autoupdate` so the container cannot self-update.  **Clients do not
  need cloudflared at all**: `wg-tcp-tunnel --web-socket --tls` dials
  Cloudflare `tcp://` ingress natively (validated against a live tunnel,
  2026-08-11 — see `Docs/CLOUDFLARE_ZERO_TRUST.md`).  The legacy `Dockerfile`
  variants do not bundle cloudflared; if they are ever used to run the
  dashboard-managed tunnels, they must adopt the same pinned stage first.
* The Rust toolchain image used by the `rust-builder` stage
  (`rust:1.90-alpine`) is now pinned by SHA-256 digest
  (`rust:1.90-alpine@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26`)
  in all four Dockerfiles.  Use `scripts/pin-rust-image.sh` to refresh
  the digest on CI when upgrading the Rust toolchain version.
* `Src/sbin/cat-tor-config.sh` and the broader `/etc/tor` layout
  rely on the `tor` group being readable by `wiregate`.  Group
  membership is set at image build time; if you bind-mount a Tor
  configuration directory from the host its DAC ownership must be
  preserved.

### Reporting

Email security disclosures to the address listed at the top of this
file.  Do **not** open public issues for security-affecting bugs in
the helper scripts under `Src/sbin/` — a misbehaving helper is the
primary attack surface of the image and warrants coordinated
disclosure.
