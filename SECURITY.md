# Security Policy
## Supported Versions
Versions currently being supported with security updates.

| Version | Supported          |
| ------- | ------------------ |
| 0.1.4   | :white_check_mark: |
| 0.1.3   | :white_check_mark: |
| < 0.1.2   | :x:                |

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

### Known residual risks

* `iptables` / `ip6tables` / `ip` / `tc` are still granted unscoped
  via sudoers because the `iptable-rules/*.sh` scripts compose rule
  bodies dynamically.  An attacker controlling the wiregate user
  could rewrite firewall rules.  A future hardening pass should
  template these rules through a helper that validates the chain
  and target.
* The `tor-bins` and `awg-bins` source images (`noxcis/tor-bins:latest`,
  `noxcis/awg-bins:latest`) are pulled by *tag*, not digest.  These
  contain binaries with elevated effective privilege at runtime and
  should be pinned by digest in CI and rebuilt from a reproducible
  source pipeline.
* The Rust toolchain image used by the `rust-builder` stage
  (`rust:1.90-alpine`) is pinned by *version tag*, not by digest.  A
  compromised upstream tag could inject a backdoored compiler into the
  statically-linked `healthcheck` / `torflux` / `traffic-weir` /
  `wg-tcp-tunnel` binaries.  CI should pin it as
  `rust:1.90-alpine@sha256:<digest>` (see the `TODO(supply-chain)`
  markers in `Dockerfile.nonroot` / `Dockerfile.nonroot.Nuitka`).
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
