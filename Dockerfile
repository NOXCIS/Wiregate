# web-builder: Dioxus WASM bundle for the shared web/desktop UI
##########################################################
FROM --platform=${BUILDPLATFORM} rust:1.90-bookworm@sha256:3914072ca0c3b8aad871db9169a651ccfce30cf58303e5d6f2db16d1d8a7e58f AS web-builder
ARG DIOXUS_CLI_VERSION=0.7.10

RUN apt-get update && \
    apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev ca-certificates curl && \
    rm -rf /var/lib/apt/lists/*

# Pin the CLI to the workspace's Dioxus version; the binary is cached in this
# layer so only source changes invalidate the WASM build below.
RUN cargo install dioxus-cli --version "${DIOXUS_CLI_VERSION}" --locked && \
    rustup target add wasm32-unknown-unknown

WORKDIR /src
COPY ./Src/rust /src
# wiregate-ui embeds the dashboard locale JSON at compile time. Its include
# paths resolve to /static/locale in this stage because the Rust workspace is
# copied to /src (one level shallower than the host checkout's Src/rust).
COPY ./Src/static/locale /static/locale
RUN --mount=type=cache,target=/src/target,id=wiregate-web-target-v2 \
    --mount=type=cache,target=/usr/local/cargo/registry,id=wiregate-cargo-web-v2 \
    rm -rf /src/target/dx/wiregate-web/release/web/public && \
    dx build --platform web --package wiregate-web --release && \
    test -f /src/target/dx/wiregate-web/release/web/public/index.html && \
    mkdir -p /out/web && \
    cp -R /src/target/dx/wiregate-web/release/web/public/. /out/web/ && \
    cp /src/wiregate-desktop/assets/icon.png /out/web/favicon.png

# web-dist: Exportable Dioxus bundle for fast UI iteration. Build with:
#   docker build --target web-dist --output type=local,dest=/tmp/wiregate-web .
# then copy the files into a running wiregate container's static directory.
FROM scratch AS web-dist
COPY --from=web-builder /out/web /

# minimal-base: Minimal base image built from scratch (BusyBox-free)
##########################################################
FROM alpine:3.23.2@sha256:865b95f46d98cf867a156fe4a135ad3fe50d2056aa3f25ed31662dff6da4eb62 AS utils_extractor

# Copy and run mirror selection script
COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh

RUN /tmp/apk-with-retry.sh add --no-cache coreutils findutils gawk util-linux grep sed

FROM scratch AS minimal-base

# Copy utilities to /bin/
COPY --from=utils_extractor \
    /bin/mkdir /bin/chmod /bin/chown /bin/cp /bin/mv /bin/rm /bin/ln /bin/ls /bin/cat /bin/echo /bin/grep /bin/sed \
    /usr/bin/gawk /usr/bin/awk /usr/bin/cut /usr/bin/head /usr/bin/tail /usr/bin/sort /usr/bin/uniq /usr/bin/wc /usr/bin/find /usr/bin/id /usr/bin/whoami /usr/bin/test \
    /bin/

# Copy mknod to /sbin/
COPY --from=utils_extractor /bin/mknod /sbin/mknod

# Copy shell first (required before any RUN commands).  Sourced from the
# digest-pinned `utils_extractor` stage (alpine:3.23.2@sha256:…) rather
# than a floating `alpine:latest`, so the shell and musl/openssl runtime
# libraries cannot drift to an unverified image on rebuild.
COPY --from=utils_extractor /bin/sh /bin/sh

# Copy libraries (from the same digest-pinned base as the shell above)
COPY --from=utils_extractor /lib/ld-musl-*.so.1 /lib/
COPY --from=utils_extractor /lib/libc.musl-*.so.1 /lib/
COPY --from=utils_extractor /usr/lib/libz.so.1 /usr/lib/libssl.so.3 /usr/lib/libcrypto.so.3 /usr/lib/

COPY --from=utils_extractor \
    /usr/lib/libpcre2-8.so.0 /usr/lib/libacl.so.1 /usr/lib/libattr.so.1 /usr/lib/libutmps.so.0.1 /usr/lib/libskarnet.so.2.14 \
    /usr/lib/

# Create system files and directories in single operations
# Include wiregate user (UID 1001) for non-root operation
RUN /bin/echo "root:x:0:0:root:/root:/bin/sh" > /etc/passwd && \
    /bin/echo "root:x:0:" > /etc/group && \
    /bin/echo "root:*:0:0:99999:7:::" > /etc/shadow && \
    /bin/echo "tor:x:1000:1000:tor:/var/lib/tor:/bin/false" >> /etc/passwd && \
    # `wiregate` is a member of `tor` so it can read the 0640 control-port
    # cookie when CookieAuthFileGroupReadable is set. This lets the
    # unprivileged Docker HEALTHCHECK and the dashboard /health endpoint run
    # `./healthcheck --tor` without sudo while keeping the cookie unreadable
    # to other accounts on the host.
    /bin/echo "tor:x:1000:wiregate" >> /etc/group && \
    /bin/echo "wiregate:x:1001:1001:WireGate User:/WireGate:/bin/sh" >> /etc/passwd && \
    /bin/echo "wiregate:x:1001:" >> /etc/group && \
    /bin/echo "wiregate:*:1001:0:99999:7:::" >> /etc/shadow && \
    /bin/mkdir -p /tmp /var /var/tmp /var/log /var/lib /etc /dev /proc /sys /run && \
    /bin/chmod 1777 /tmp /var/tmp && \
    /bin/chmod 755 /etc && \
    /bin/chmod 640 /etc/shadow

# bedrock: Security-hardened minimal base (BusyBox-free)
##########################################################
FROM minimal-base AS bedrock

# Create device files and set permissions in single layer
# Include /dev/net/tun for WireGuard non-root operation
RUN [ ! -e /dev/null ] && /sbin/mknod /dev/null c 1 3 || true && \
    [ ! -e /dev/zero ] && /sbin/mknod /dev/zero c 1 5 || true && \
    [ ! -e /dev/random ] && /sbin/mknod /dev/random c 1 8 || true && \
    [ ! -e /dev/urandom ] && /sbin/mknod /dev/urandom c 1 9 || true && \
    /bin/mkdir -p /dev/net && \
    [ ! -e /dev/net/tun ] && /sbin/mknod /dev/net/tun c 10 200 || true && \
    /bin/chmod 666 /dev/null /dev/zero /dev/random /dev/urandom /dev/net/tun && \
    /bin/chmod 755 /bin/sh

# rust-builder: Rust build of healthcheck/torflux/traffic-weir/wg-tcp-tunnel
# and the v3 dashboard server. Drops the old C++/Boost wgtcptunnel-builder
# stage; artefacts land under /out with production names.
##########################################################
FROM rust:1.90-alpine@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26 AS rust-builder
ARG TARGETPLATFORM

COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh && \
    /tmp/apk-with-retry.sh add --no-cache musl-dev build-base pkgconfig

WORKDIR /src
COPY ./Src/rust /src
RUN --mount=type=cache,target=/src/target,id=wiregate-rust-target-v2 \
    --mount=type=cache,target=/usr/local/cargo/registry,id=wiregate-cargo-rust-v2 \
    cargo build --release \
        --bin healthcheck --bin torflux --bin traffic-weir --bin wg-tcp-tunnel \
        --bin wiregate-server && \
    mkdir -p /out && \
    cp target/release/healthcheck     /out/healthcheck && \
    cp target/release/torflux         /out/torflux && \
    cp target/release/traffic-weir    /out/traffic-weir && \
    cp target/release/wg-tcp-tunnel   /out/wg-tcp-tunnel && \
    cp target/release/wiregate-server /out/wiregate-server

# cloudflared-download: digest-verified cloudflared release binary for the
# server-side Cloudflare Tunnel manager (see Docs/CLOUDFLARE_ZERO_TRUST.md).
# Fetched by exact version + verified by SHA-256 checksum — never a floating
# tag.  The manager runs it with --no-autoupdate so the container can never
# self-update to an unverified build.
##########################################################
FROM alpine:3.23.2@sha256:865b95f46d98cf867a156fe4a135ad3fe50d2056aa3f25ed31662dff6da4eb62 AS cloudflared-download
ARG TARGETARCH
ARG CLOUDFLARED_VERSION=2026.7.3
ARG CLOUDFLARED_AMD64_SHA256=9d71c677db00134c1bd4144b7783486b654ad281b1ea62b4972098d19f770f17
ARG CLOUDFLARED_ARM64_SHA256=65259e652a7bea08bf5df603233ab22b8bf3116af8df9f9206209af6a1b955c0
RUN if [ "${TARGETARCH}" = "arm64" ]; then \
        URL="https://github.com/cloudflare/cloudflared/releases/download/${CLOUDFLARED_VERSION}/cloudflared-linux-arm64"; \
        SHA="${CLOUDFLARED_ARM64_SHA256}"; \
    else \
        URL="https://github.com/cloudflare/cloudflared/releases/download/${CLOUDFLARED_VERSION}/cloudflared-linux-amd64"; \
        SHA="${CLOUDFLARED_AMD64_SHA256}"; \
    fi; \
    wget -q -O /cloudflared "${URL}" && \
    echo "${SHA}  /cloudflared" | sha256sum -c - && \
    chmod +x /cloudflared

# runtime-deps: Prepare runtime dependencies
##########################################################
FROM alpine:3.23.2@sha256:865b95f46d98cf867a156fe4a135ad3fe50d2056aa3f25ed31662dff6da4eb62 AS runtime-deps
# Copy and run mirror selection script, then install packages and create directories
COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh && \
    /tmp/apk-with-retry.sh add --no-cache \
        wireguard-tools iptables ip6tables iproute2 tzdata sudo tor ca-certificates \
        net-tools bash openssl tini-static iperf3 && \
    # Verify Tor installation includes GEOIP files
    ls -la /usr/share/tor/ && \
    echo "Tor GEOIP files check:" && \
    if [ -f /usr/share/tor/geoip ] && [ -f /usr/share/tor/geoip6 ]; then \
        echo "GEOIP files found in Alpine Tor package"; \
    else \
        echo "GEOIP files missing, checking if they exist elsewhere..."; \
        find /usr -name "geoip*" 2>/dev/null || echo "No GEOIP files found in /usr"; \
    fi

# Final stage: Minimal WireGate container (Non-Root User Support)
##########################################################
FROM bedrock AS final

# OCI Image Spec annotations (replaces the legacy `LABEL maintainer`).
# CI may inject org.opencontainers.image.revision / .created via --label
# at `docker build` time to add commit-SHA / build-timestamp provenance.
LABEL org.opencontainers.image.title="WireGate" \
      org.opencontainers.image.description="WireGate non-root Rust + Dioxus image - WireGuard/AmneziaWG dashboard with integrated Tor and DNSCrypt." \
      org.opencontainers.image.vendor="NOXCIS" \
      org.opencontainers.image.authors="NOXCIS" \
      org.opencontainers.image.source="https://github.com/NOXCIS/WireGate" \
      org.opencontainers.image.url="https://wiregate.org" \
      org.opencontainers.image.documentation="https://github.com/NOXCIS/WireGate/blob/main/README.md" \
      org.opencontainers.image.licenses="GPL-3.0-or-later"

# Set environment variables and create directories in single layer
ENV TZ=UTC
ENV WGD_CONF_PATH="/etc/wireguard"
RUN mkdir -p /WireGate /etc/wireguard /var/lib/tor /var/log/tor /proc /sys /dev/pts /dev/net && \
    # Ensure /dev/net/tun exists with proper permissions for non-root access
    [ ! -e /dev/net/tun ] && /sbin/mknod /dev/net/tun c 10 200 || true && \
    /bin/chmod 666 /dev/net/tun

WORKDIR /WireGate

# Copy runtime binaries in grouped operations
COPY --from=runtime-deps \
    /usr/bin/wg /usr/bin/wg-quick /usr/bin/sudo /usr/bin/tor \
    /usr/bin/iperf3 \
    /usr/bin/

COPY --from=runtime-deps \
    /usr/sbin/iptables /usr/sbin/ip6tables /usr/sbin/iptables-restore /usr/sbin/ip6tables-restore \
    /sbin/modprobe /sbin/lsmod /sbin/ip /sbin/tc \
    /sbin/

COPY --from=runtime-deps \
    /bin/netstat /bin/bash /bin/hostname /bin/sleep /bin/date /bin/stat /bin/base64 /bin/sync \
    /usr/bin/readlink /usr/bin/od /usr/bin/tr /usr/bin/basename \
    /bin/

# tini becomes PID 1: it reaps SIGCHLD for orphaned tor/torflux children
# and forwards SIGTERM/SIGINT cleanly to entrypoint.sh, fixing zombie
# accumulation and shutdown latency under bash-as-init.
COPY --from=runtime-deps /sbin/tini-static /sbin/tini

# Copy libraries in grouped operations
COPY --from=runtime-deps /lib/ld-musl-*.so.1 /lib/

COPY --from=runtime-deps \
    /usr/lib/libevent-2.1.so.7 /usr/lib/libz.so.1 \
    /usr/lib/libssl.so.3 /usr/lib/libcrypto.so.3 \
    /usr/lib/libiperf.so.0 /usr/lib/libiperf.so.0.0.0 \
    /usr/lib/libmnl.so.0 /usr/lib/libnftnl.so.11 /usr/lib/libreadline.so.8 /usr/lib/libncursesw.so.6 \
    /usr/lib/liblzma.so.5 /usr/lib/libzstd.so.1 \
    /usr/lib/libseccomp.so.2 /usr/lib/libcap.so.2 /usr/lib/libelf.so.1 /usr/lib/libxtables.so.12 \
    /usr/lib/

COPY --from=runtime-deps /usr/lib/xtables /usr/lib/xtables

# Setup sudo and copy configuration files
RUN /bin/mkdir -p /usr/lib/sudo /etc/sudoers.d

COPY --from=runtime-deps \
    /usr/lib/sudo/libsudo_util.so.0 /usr/lib/sudo/sudoers.so /usr/lib/sudo/sudo_intercept.so /usr/lib/sudo/sudo_noexec.so \
    /usr/lib/sudo/

COPY --from=runtime-deps /usr/share/zoneinfo /usr/share/zoneinfo
COPY --from=runtime-deps /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=runtime-deps /etc/tor /etc/tor
COPY --from=runtime-deps /usr/share/tor /usr/share/tor
COPY --from=runtime-deps /etc/sudoers /etc/sudoers

# Configure sudo for wiregate user - principle-of-least-privilege grants.
#
# Every privileged operation is mediated by a tightly-scoped helper under
# /WireGate/sbin/.  Each helper hardcodes its target paths and rejects
# argv that does not match its inline whitelist, so the sudoers grants
# below cannot be repurposed to chown / chmod / kill / unlink arbitrary
# files even if an attacker fully controls the wiregate user.
#
# Disable requiretty so sudo works from scripts that have no controlling
# terminal (the dashboard's subprocess spawns).
RUN /bin/echo "Defaults:wiregate !requiretty" > /etc/sudoers.d/wiregate && \
    /bin/echo "Defaults:wiregate secure_path=\"/WireGate/sbin:/usr/sbin:/sbin:/usr/bin:/bin\"" >> /etc/sudoers.d/wiregate && \
    # Network plane: bare ip/iptables/tc grants removed.  `ip` operations
    # go through the scoped ip-netlink.sh helper; iptables calls come from
    # hook scripts executed as root by run-wg-hook.sh (which validates
    # paths before execution).  traffic-weir invokes tc internally via
    # its own sudo grant.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/ip-netlink.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/run-wg-hook.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /sbin/modprobe sch_hfsc, /sbin/modprobe amneziawg, /sbin/modprobe wireguard" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /sbin/lsmod" >> /etc/sudoers.d/wiregate && \
    # WireGuard / AmneziaWG userspace tools.  `wg set/setconf/syncconf`
    # needs root for netlink; `wg show/genkey/pubkey/genpsk` does not
    # but the binary itself enforces no-op semantics in those cases.
    # We grant the whole binary path; argv shape is enforced by
    # SecureCommandExecutor in the dashboard.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /usr/bin/wg, /usr/bin/awg, /usr/bin/wg-quick, /usr/bin/awg-quick" >> /etc/sudoers.d/wiregate && \
    # Long-running WireGate binaries that need root for raw sockets /
    # tc / netlink.  Argument shape is enforced inside each binary.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/traffic-weir" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/torflux" >> /etc/sudoers.d/wiregate && \
    # Scoped helpers replace the former unconstrained chown/chmod/mkdir/
    # ln/mknod/kill/rm grants.  See Src/sbin/*.sh for each helper's
    # argument whitelist and target paths.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/fix-permissions.sh" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/fix-config-perms.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/link-awg-config.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/kill-dashboard.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/clean-tor-log.sh" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/init-tor-dirs.sh" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/chmod-conf-path.sh" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/wg-quick-up.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/wg-quick-down.sh *" >> /etc/sudoers.d/wiregate && \
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/testing-mode-iptables.sh" >> /etc/sudoers.d/wiregate && \
    # Tor configuration publish/read helpers (pre-existing).  Argument
    # is constrained to `main` or `dns`.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/publish-tor-config.sh main, /WireGate/sbin/publish-tor-config.sh dns" >> /etc/sudoers.d/wiregate && \
    # Tor's SAVECONF rewrites /etc/tor/{torrc,dnstorrc} with mode 0600,
    # so the unprivileged wiregate user cannot read the live config to
    # display in the dashboard.  cat-tor-config.sh canonicalises the
    # path with readlink -f and refuses any resolution outside
    # /etc/tor/{torrc,dnstorrc}.
    /bin/echo "wiregate ALL=(root) NOPASSWD: /WireGate/sbin/cat-tor-config.sh main, /WireGate/sbin/cat-tor-config.sh dns" >> /etc/sudoers.d/wiregate && \
    # Run-as-tor grant: the dashboard launches the Tor daemon as the tor
    # user (UID 1000).  No cleartext password is ever passed; Tor
    # authenticates via a cookie file readable by group `tor` (wiregate is
    # a member).  The legacy Python vanguards helper is not shipped.
    /bin/echo "wiregate ALL=(tor) NOPASSWD: /usr/bin/tor" >> /etc/sudoers.d/wiregate && \
    /bin/chmod 440 /etc/sudoers.d/wiregate

# Verify GEOIP files are properly copied from runtime-deps
RUN echo "Verifying GEOIP files in final image:" && \
    ls -la /usr/share/tor/ && \
    if [ -f /usr/share/tor/geoip ] && [ -f /usr/share/tor/geoip6 ]; then \
        echo "GEOIP files successfully copied to final image"; \
        echo "geoip file size: $(wc -l < /usr/share/tor/geoip) lines"; \
        echo "geoip6 file size: $(wc -l < /usr/share/tor/geoip6) lines"; \
    else \
        echo "ERROR: GEOIP files missing in final image!"; \
        exit 1; \
    fi

# Remove build-only utilities that aren't needed at runtime
# These utilities are only used in minimal-base/bedrock build stages, not at runtime
# cp, gawk, id, whoami are not in audit_shell.sh's allow-list and not used in wiregate.sh
RUN rm -f /bin/cp /bin/gawk /usr/bin/gawk /usr/bin/id /usr/bin/whoami 2>/dev/null || true

# Copy application files and set permissions in single layer
COPY ./Src/iptable-rules /WireGate/iptable-rules
COPY ./Src/iptable-rules /WireGate/iptable-rules-ro
COPY ./Src/wiregate.sh ./Src/entrypoint.sh /WireGate/
# /WireGate/sbin contains the scoped sudo helpers (fix-permissions,
# fix-config-perms, link-awg-config, kill-dashboard, clean-tor-log,
# init-tor-dirs, chmod-conf-path, wg-quick-up, wg-quick-down) plus
# publish-tor-config.sh / cat-tor-config.sh.  Each helper hardcodes its
# paths so the matching sudoers grants cannot be repurposed.
COPY ./Src/sbin /WireGate/sbin
COPY ./Src/dnscrypt /WireGate/dnscrypt
# audit_shell.sh is the defence-in-depth utility-command wrapper.  It
# is NOT a security boundary - privileged operations go through
# /WireGate/sbin/<helper>.sh via sudo - but it does (a) refuse any
# command outside a curated allow-list and (b) write a structured
# audit log under /WireGate/log/audit.log of every invocation.
COPY ./Src/audit_shell.sh /WireGate/audit_shell.sh

# Copy CPS pattern library into container
COPY ./configs/cps_patterns /WireGate/configs/cps_patterns

RUN chmod +x /WireGate/wiregate.sh /WireGate/entrypoint.sh /WireGate/audit_shell.sh /WireGate/sbin/*.sh

# Copy the Dioxus web client (WASM) built in the web-builder stage.
COPY --from=web-builder /out/web /WireGate/static/app/dist
COPY ./Src/static/locale /WireGate/static/locale
COPY ./LICENSE ./NOTICE /WireGate/

# Copy external binaries.
# TODO(supply-chain): these source images are pulled by floating tag, not
# digest.  They ship binaries with elevated runtime privilege, so CI
# should pin them as `noxcis/tor-bins@sha256:<digest>` /
# `noxcis/awg-bins@sha256:<digest>` from a reproducible build pipeline.
# See SECURITY.md "Known residual risks".  Do not invent a digest here.
COPY --from=noxcis/tor-bins:latest /lyrebird /webtunnel /snowflake /usr/local/bin/
RUN mv /usr/local/bin/lyrebird /usr/local/bin/obfs4

COPY --from=noxcis/awg-bins:latest /amneziawg-go /awg /awg-quick /usr/bin/

# Copy the Rust server and native helper binaries built in rust-builder.
COPY --from=rust-builder /out/torflux      /WireGate/torflux
COPY --from=rust-builder /out/traffic-weir /WireGate/traffic-weir
COPY --from=rust-builder /out/healthcheck  /WireGate/healthcheck
COPY --from=rust-builder /out/wg-tcp-tunnel /WireGate/wg-tcp-tunnel
COPY --from=rust-builder /out/wiregate-server /WireGate/wiregate-server
COPY --from=cloudflared-download /cloudflared /WireGate/cloudflared

RUN chmod +x /WireGate/torflux /WireGate/traffic-weir /WireGate/healthcheck /WireGate/wg-tcp-tunnel /WireGate/wiregate-server /WireGate/cloudflared

# Set ownership and permissions before switching to wiregate user
# Make /etc/wireguard writable by wiregate user (group ownership)
RUN /bin/chown -R wiregate:wiregate /WireGate && \
    # Create directories that wiregate user needs to write to
    /bin/mkdir -p /WireGate/db /WireGate/log /WireGate/SSL_CERT /etc/amnezia/amneziawg && \
    /bin/chown -R wiregate:wiregate /WireGate/db /WireGate/log /WireGate/SSL_CERT /etc/amnezia/amneziawg && \
    /bin/chmod -R 755 /WireGate/db /WireGate/log /WireGate/SSL_CERT && \
    /bin/chmod 755 /etc/amnezia/amneziawg && \
    # Make iptable-rules writable by wiregate user
    /bin/chown -R wiregate:wiregate /WireGate/iptable-rules && \
    /bin/chmod -R 755 /WireGate/iptable-rules && \
    # Make /etc/wireguard writable by wiregate user (via group or direct ownership)
    # Using group ownership so wiregate can write configs
    /bin/chown -R wiregate:wiregate /etc/wireguard && \
    /bin/chmod 775 /etc/wireguard && \
    # Ensure Tor directories exist and are accessible
    /bin/chown -R tor:tor /var/lib/tor /var/log/tor /etc/tor && \
    /bin/chmod 750 /var/lib/tor && \
    /bin/chmod 755 /var/log/tor /etc/tor

# start-period of 180s covers cold-start Tor bootstrap (can take 60-120s
# with bridges) plus dashboard startup. Docker uses the CMD's exit code
# directly; no `|| exit 1` shim needed.
HEALTHCHECK --interval=30s --timeout=10s --start-period=180s --retries=3 CMD \
    /WireGate/healthcheck --dashboard

# Switch to non-root user for security
# WireGuard operations will use sudo for privileged commands
USER wiregate

ENTRYPOINT ["/sbin/tini", "-g", "--", "/WireGate/entrypoint.sh"]
STOPSIGNAL SIGTERM

