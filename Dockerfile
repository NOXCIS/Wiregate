# node: FRONTEND - Vite + Vue3 Builder with pnpm (Enhanced Security)
##########################################################
FROM --platform=${BUILDPLATFORM} node:iron-alpine3.20 AS node
ARG DASHBOARD_MODE=production
WORKDIR /static/app

# Install pnpm (retry: build-time DNS can transiently fail with EAI_AGAIN)
RUN i=1; \
    until npm install -g pnpm; do \
      if [ "$i" -ge 5 ]; then echo "npm install -g pnpm failed after 5 attempts"; exit 1; fi; \
      echo "pnpm global install attempt $i failed, retrying in 15s..."; \
      i=$((i + 1)); \
      sleep 15; \
    done
COPY ./Src/static /static
ENV CI=true
ENV DASHBOARD_MODE=${DASHBOARD_MODE}
RUN pnpm install --frozen-lockfile && pnpm run build

# minimal-base: Minimal base image built from scratch (BusyBox-free)
##########################################################
FROM alpine:latest AS utils_extractor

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

# Copy shell first (required before any RUN commands)
COPY --from=alpine:latest /bin/sh /bin/sh

# Copy libraries
COPY --from=alpine:latest /lib/ld-musl-*.so.1 /lib/
COPY --from=alpine:latest /lib/libc.musl-*.so.1 /lib/
COPY --from=alpine:latest /usr/lib/libz.so.1 /usr/lib/libssl.so.3 /usr/lib/libcrypto.so.3 /usr/lib/

COPY --from=utils_extractor \
    /usr/lib/libpcre2-8.so.0 /usr/lib/libacl.so.1 /usr/lib/libattr.so.1 /usr/lib/libutmps.so.0.1 /usr/lib/libskarnet.so.2.14 \
    /usr/lib/

# Create system files and directories in single operations
RUN /bin/echo "root:x:0:0:root:/root:/bin/sh" > /etc/passwd && \
    /bin/echo "root:x:0:" > /etc/group && \
    /bin/echo "root:*:0:0:99999:7:::" > /etc/shadow && \
    /bin/echo "tor:x:1000:1000:tor:/var/lib/tor:/bin/false" >> /etc/passwd && \
    /bin/echo "tor:x:1000:" >> /etc/group && \
    /bin/mkdir -p /tmp /var /var/tmp /var/log /var/lib /etc /dev /proc /sys /run && \
    /bin/chmod 1777 /tmp /var/tmp && \
    /bin/chmod 755 /etc && \
    /bin/chmod 640 /etc/shadow

# bedrock: Security-hardened minimal base (BusyBox-free)
##########################################################
FROM minimal-base AS bedrock

# Create device files and set permissions in single layer
RUN [ ! -e /dev/null ] && /sbin/mknod /dev/null c 1 3 || true && \
    [ ! -e /dev/zero ] && /sbin/mknod /dev/zero c 1 5 || true && \
    [ ! -e /dev/random ] && /sbin/mknod /dev/random c 1 8 || true && \
    [ ! -e /dev/urandom ] && /sbin/mknod /dev/urandom c 1 9 || true && \
    /bin/chmod 666 /dev/null /dev/zero /dev/random /dev/urandom && \
    /bin/chmod 755 /bin/sh

# binary-builder-deps: Base Image with Python dependencies (RAPID DEVELOPMENT)
##########################################################
FROM python:3.13-alpine AS base_dependencies
WORKDIR /build

COPY ./Src/requirements.in ./Src/requirements.lock ./

# Copy and run mirror selection script, then install packages
COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh && \
    /tmp/apk-with-retry.sh add --no-cache \
        py3-virtualenv py3-pip musl-dev build-base zlib-dev libffi-dev openssl-dev \
        linux-headers rust cargo upx wget openldap-dev ccache postgresql-dev \
        wireguard-tools iproute2 iptables && \
    python3 -m venv venv && \
    venv/bin/pip install --upgrade pip && \
    venv/bin/pip install --require-hashes --no-deps -r requirements.lock

# rust-builder: Rust build of healthcheck/torflux/traffic-weir/wg-tcp-tunnel.
# These were ported from Go (see Src/rust/). Static musl binaries produced
# here ship directly to the final image in place of the old Go artefacts.
##########################################################
FROM rust:1.90-alpine@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26 AS rust-builder
ARG TARGETPLATFORM

COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh && \
    /tmp/apk-with-retry.sh add --no-cache musl-dev build-base pkgconfig

WORKDIR /src
COPY ./Src/rust /src

# Native musl build; the target triple is already the host's musl target
# because rust:*-alpine is musl-native. Release profile in the workspace
# manifest pins lto=fat, codegen-units=1, strip=symbols to match the old
# Go `-s -w` binary sizes. wg-tcp-tunnel is the Rust replacement for the
# former C++/Boost.Asio implementation (static, no OpenSSL/Boost deps).
RUN cargo build --release \
        --bin healthcheck --bin torflux --bin traffic-weir --bin wg-tcp-tunnel && \
    mkdir -p /out && \
    cp target/release/healthcheck   /out/healthcheck && \
    cp target/release/torflux       /out/torflux && \
    cp target/release/traffic-weir  /out/traffic-weir && \
    cp target/release/wg-tcp-tunnel /out/wg-tcp-tunnel

# pybuilder: Python binary builder
##########################################################
FROM base_dependencies AS pybuilder
WORKDIR /build

# Copy all source files in single operation
COPY ./Src/wiregate /build/wiregate/
COPY ./Src/wiregate.py ./
COPY ./Src/vanguards /build/vanguards/
COPY ./Src/vanguards.py ./

# Build both Python binaries in single layer
RUN venv/bin/pyinstaller \
        --onefile --clean --distpath=/build/dist --name=wiregate \
        --hidden-import=wiregate.modules.DataBase.PostgresSync \
        --collect-submodules=wiregate.modules.DataBase \
        wiregate.py && \
    venv/bin/pyinstaller \
        --onefile --clean --distpath=/build/dist --name=vanguards \
        vanguards.py

# runtime-deps: Prepare runtime dependencies
##########################################################
FROM alpine:latest AS runtime-deps

# Copy and run mirror selection script, then install packages and create directories
COPY scripts/select-mirror.sh scripts/apk-with-retry.sh /tmp/
RUN chmod +x /tmp/select-mirror.sh /tmp/apk-with-retry.sh && /tmp/select-mirror.sh && \
    /tmp/apk-with-retry.sh add --no-cache \
        wireguard-tools iptables ip6tables iproute2 tzdata sudo tor ca-certificates \
        net-tools bash openssl && \
    mkdir -p /runtime-files/bin /runtime-files/sbin /runtime-files/usr/bin /runtime-files/usr/sbin \
             /runtime-files/lib /runtime-files/usr/lib /runtime-files/etc /runtime-files/usr/share && \
    # Verify Tor installation includes GEOIP files
    ls -la /usr/share/tor/ && \
    echo "Tor GEOIP files check:" && \
    if [ -f /usr/share/tor/geoip ] && [ -f /usr/share/tor/geoip6 ]; then \
        echo "GEOIP files found in Alpine Tor package"; \
    else \
        echo "GEOIP files missing, checking if they exist elsewhere..."; \
        find /usr -name "geoip*" 2>/dev/null || echo "No GEOIP files found in /usr"; \
    fi

# Final stage: Minimal WireGate container
##########################################################
FROM bedrock AS final

LABEL maintainer="NOXCIS"

# Set environment variables and create directories in single layer
ENV TZ=UTC
ENV WGD_CONF_PATH="/etc/wireguard"
RUN mkdir -p /WireGate /etc/wireguard /var/lib/tor /var/log/tor /proc /sys /dev/pts

WORKDIR /WireGate

# Copy runtime binaries in grouped operations
COPY --from=runtime-deps \
    /usr/bin/wg /usr/bin/wg-quick /usr/bin/sudo /usr/bin/tor \
    /usr/bin/

COPY --from=runtime-deps \
    /usr/sbin/iptables /usr/sbin/ip6tables /usr/sbin/iptables-restore /usr/sbin/ip6tables-restore \
    /sbin/modprobe /sbin/lsmod /sbin/ip /sbin/tc \
    /sbin/

COPY --from=runtime-deps \
    /bin/netstat /bin/bash /bin/hostname /bin/sleep /bin/date /bin/stat /bin/base64 /bin/sync \
    /usr/bin/readlink /usr/bin/od /usr/bin/tr /usr/bin/basename \
    /bin/

# Copy libraries in grouped operations
COPY --from=runtime-deps /lib/ld-musl-*.so.1 /lib/

COPY --from=runtime-deps \
    /usr/lib/libevent-2.1.so.7 /usr/lib/libz.so.1 \
    /usr/lib/libssl.so.3 /usr/lib/libcrypto.so.3 \
    /usr/lib/libmnl.so.0 /usr/lib/libnftnl.so.11 /usr/lib/libreadline.so.8 /usr/lib/libncursesw.so.6 \
    /usr/lib/liblzma.so.5 /usr/lib/libzstd.so.1 \
    /usr/lib/libseccomp.so.2 /usr/lib/libcap.so.2 /usr/lib/libelf.so.1 /usr/lib/libxtables.so.12 \
    /usr/lib/

COPY --from=runtime-deps /usr/lib/xtables /usr/lib/xtables

# Setup sudo and copy configuration files
RUN /bin/mkdir -p /usr/lib/sudo

COPY --from=runtime-deps \
    /usr/lib/sudo/libsudo_util.so.0 /usr/lib/sudo/sudoers.so /usr/lib/sudo/sudo_intercept.so /usr/lib/sudo/sudo_noexec.so \
    /usr/lib/sudo/

COPY --from=runtime-deps /usr/share/zoneinfo /usr/share/zoneinfo
COPY --from=runtime-deps /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=runtime-deps /etc/tor /etc/tor
COPY --from=runtime-deps /usr/share/tor /usr/share/tor
COPY --from=runtime-deps /etc/sudoers /etc/sudoers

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
COPY ./Src/wiregate.sh ./Src/entrypoint.sh /WireGate/
COPY ./Src/dnscrypt /WireGate/dnscrypt
COPY ./Src/audit_shell.sh /WireGate/audit_shell.sh
COPY ./Src/sbin /WireGate/sbin

# Copy CPS pattern library into container
COPY ./configs/cps_patterns /WireGate/configs/cps_patterns

RUN chmod +x /WireGate/wiregate.sh /WireGate/entrypoint.sh /WireGate/audit_shell.sh /WireGate/sbin/*.sh

# Copy frontend assets
COPY --from=node /static/app/dist /WireGate/static/app/dist
COPY --from=node /static/app/public /WireGate/static/app/public
COPY --from=node /static/locale /WireGate/static/locale

# Copy external binaries
COPY --from=noxcis/tor-bins:latest /lyrebird /webtunnel /snowflake /usr/local/bin/
RUN mv /usr/local/bin/lyrebird /usr/local/bin/obfs4

COPY --from=noxcis/awg-bins:latest /amneziawg-go /awg /awg-quick /usr/bin/

# Copy built binaries and set permissions
COPY --from=pybuilder /build/dist/wiregate /build/dist/vanguards /WireGate/
# Alembic migration scripts are loaded from disk at runtime (not bundled into
# the onefile binary), so ship them as plain files alongside the binary.
COPY ./Src/wiregate/migrations /WireGate/migrations
COPY ./Src/alembic.ini /WireGate/alembic.ini
COPY --from=rust-builder /out/torflux      /WireGate/torflux
COPY --from=rust-builder /out/traffic-weir /WireGate/traffic-weir
COPY --from=rust-builder /out/healthcheck  /WireGate/healthcheck
COPY --from=rust-builder /out/wg-tcp-tunnel /WireGate/wg-tcp-tunnel

RUN chmod +x /WireGate/wiregate /WireGate/vanguards /WireGate/torflux /WireGate/traffic-weir /WireGate/healthcheck /WireGate/wg-tcp-tunnel

HEALTHCHECK --interval=30s --timeout=10s --start-period=30s --retries=3 CMD \
    /WireGate/healthcheck --dashboard || exit 1

ENTRYPOINT ["/WireGate/entrypoint.sh"]
STOPSIGNAL SIGTERM
