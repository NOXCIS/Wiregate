# Security Policy
## Supported Versions
Versions currently being supported with security updates.

| Version | Supported          |
| ------- | ------------------ |
| 3.0.0+ (Rust + Dioxus) | :white_check_mark: |
| orangutan-v2.0.0 – 2.0.1 | :warning: security fixes only |
| < orangutan-v2.0.0 | :x:                |

## Container Hardening (non-root images)

The `Dockerfile.nonroot` image (and the identical default `Dockerfile`) implements
defence-in-depth around the privileged operations that a WireGuard +
Tor server inherently needs.  The design notes below document the
trust model so that operators understand both what the image protects
against and the explicit trade-offs that remain.

### Runtime user model

* The container runs as the non-root user `wiregate` (UID 1001).
* `tini` (statically linked) is PID 1; it reaps zombies (orphaned
  `tor` / `torflux` children) and forwards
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
| `ip-netlink.sh <sub> <if> [addr]`| Scoped `ip addr` show / flush / add; validates iface |
| `run-wg-hook.sh <path>`         | Execute a hook script; validates path + `sh -n`     |
| `fix-permissions.sh`            | Idempotent chown/chmod of hard-coded WireGate paths |
| `fix-config-perms.sh <basename>`| Per-config fixup; basename whitelisted via regex    |
| `link-awg-config.sh <basename>` | Create `/etc/amnezia/amneziawg/<x>` symlink         |
| `kill-dashboard.sh <pid> <sig>` | Signal only allow-listed comm names; rejects PID 1  |
| `clean-tor-log.sh`              | `rm -f` hard-coded Tor circuit log                  |
| `init-tor-dirs.sh`              | Create / chown / chmod `/var/{lib,log}/tor`         |
| `chmod-conf-path.sh`            | `chmod -R 755` only inside `/etc/wireguard`         |
| `wg-quick-up.sh <wg/awg> <if>`  | Bring interface up; variant + ifname whitelisted    |
| `wg-quick-down.sh <wg/awg> <if>`| Bring interface down; same constraints              |
| `testing-mode-iptables.sh`      | Apply the fixed testing-mode rule set               |
| `publish-tor-config.sh main\|dns`| Stage torrc atomically into `/etc/tor/`            |
| `cat-tor-config.sh main\|dns`   | Read torrc (root-owned 0600) for the dashboard      |

Direct grants are limited to the WireGuard/AmneziaWG binaries, `traffic-weir`,
`torflux`, `modprobe` for three named modules, `lsmod`, and running `/usr/bin/tor`
as the `tor` user. The server and native helpers are Rust binaries; there is no
Python interpreter or helper in the runtime image.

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

* Base images are pinned by SHA-256 digest: `rust:1.90-bookworm`,
  `rust:1.90-alpine`, and `alpine:3.23.2` in `Dockerfile.nonroot`. Both build
  stages use those digests; there is no floating `alpine:latest` or
  `python:latest` source. Run `scripts/pin-rust-image.sh [tag]` to refresh the
  Rust digests when upgrading the toolchain.
* The Dioxus CLI is installed from crates.io at the workspace version
  (`0.7.10`) with `--locked`, so its transitive dependencies come from the
  committed `Cargo.lock`.
* Rust dependencies are locked by `Src/rust/Cargo.lock`; release binaries are
  built with `cargo build --release` in the digest-pinned builder stage and only
  the resulting static binaries are copied into the final image.
* Alpine APK installation uses HTTPS for the curated mirror list in
  `scripts/select-mirror.sh`. This complements (not replaces) APK's
  signed-index verification.
* `cloudflared` is downloaded by exact version and verified by SHA-256 before it
  is copied into the final image. The server runs it with `--no-autoupdate`.
* The final image has no package manager, compiler, pip, npm, or Python
  runtime. Removing the build toolchain from the runtime materially reduces the
  post-exploitation surface compared with the V2 images.

### Cloudflare Zero Trust tunnel

* API tokens and per-route tunnel tokens are encrypted at rest with a
  Fernet key derived from `CF_ENC_KEY` (dashboard settings file mode
  0600; tunnel tokens in `cloudflare_tunnels.token_enc`).  The API
  token is never stored in the database and no endpoint returns it
  (masked `••••`).
* `cloudflared` is spawned with the tunnel token via the `TUNNEL_TOKEN`
  environment variable — never argv — so the token does not appear in
  `/proc` or process listings.
* `redact_secrets()` in `Src/rust/wiregate-system/src/tunnel.rs` masks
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
  2026-08-11 — see `Docs/CLOUDFLARE_ZERO_TRUST.md`).  The default `Dockerfile`
  is a byte-for-byte copy of `Dockerfile.nonroot` and bundles the same pinned
  cloudflared stage.
* Both Rust toolchain images (web and server builders) are pinned by SHA-256
  digest. Use `scripts/pin-rust-image.sh` to refresh them on CI when upgrading
  the toolchain version.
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
