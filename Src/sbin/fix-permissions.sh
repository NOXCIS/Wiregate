#!/bin/sh
set -euo pipefail
# Idempotent permission-fix helper invoked from entrypoint.sh after the
# container has come up under a non-root user. Replaces the unscoped
# `sudo chown` / `sudo chmod` block that used to live directly in
# entrypoint.sh. Hardcodes every path it touches so the sudoers grant
# (`wiregate ALL=(root) NOPASSWD: /WireGate/sbin/fix-permissions.sh`)
# cannot be abused to chown / chmod arbitrary files.
#
# Takes no arguments; rejects all argv (defence in depth).
if [ "$#" -ne 0 ]; then
    printf '%s: takes no arguments (got %d)\n' "$(basename "$0")" "$#" >&2
    exit 2
fi

# Best-effort chown/chmod, but never *silently* best-effort: on hosts where
# container root cannot chown bind-mounted files (userns-remap, rootless
# Docker, NFS root-squash) every call below would fail behind
# `2>/dev/null || true` and surface later as cryptic "Permission denied"
# errors (dnscrypt sed tempfile, torrc publish, ...). Collect the failed
# commands and end with an actionable host-side remediation instead.
_perm_failures=""

_try() {
    if ! "$@" 2>/dev/null; then
        _perm_failures="${_perm_failures}  $*\n"
    fi
}

# /WireGate/{db,log,SSL_CERT}: runtime state, owned by wiregate.
for _d in /WireGate/db /WireGate/log /WireGate/SSL_CERT; do
    [ -e "$_d" ] || continue
    _try /bin/chown -R wiregate:wiregate "$_d"
    _try /bin/chmod -R 755 "$_d"
done

# /WireGate/dnscrypt: bind-mounted from host; reclaim for wiregate so the
# in-place `sed -i` toggling the SOCKS proxy can write a sibling tempfile.
if [ -e /WireGate/dnscrypt ]; then
    _try /bin/chown -R wiregate:wiregate /WireGate/dnscrypt
    _try /bin/chmod -R u+rwX /WireGate/dnscrypt
fi

# /WireGate/master-key: bind-mounted from host; wiregate.sh writes master.conf here.
if [ -e /WireGate/master-key ]; then
    _try /bin/chown -R wiregate:wiregate /WireGate/master-key
    _try /bin/chmod -R u+rwX /WireGate/master-key
fi

# /etc/wireguard: wg-quick creates *.conf as root:root mode 0600; we
# need wiregate to be able to read/write its own configs.
# Directories are 755 (traversable), *.conf files are 600 to avoid
# "world accessible" warnings from wg-quick / awg-quick.
if [ -e /etc/wireguard ]; then
    _try /bin/chown -R wiregate:wiregate /etc/wireguard
    _try find /etc/wireguard -type d -exec /bin/chmod 755 {} +
    _try find /etc/wireguard -type f -name '*.conf' -exec /bin/chmod 600 {} +
    _try find /etc/wireguard -type f ! -name '*.conf' -exec /bin/chmod 644 {} +
fi

# /etc/amnezia/amneziawg: awg-quick cwd + entrypoint iptable-rules symlink;
# must be writable by wiregate (see link-awg-config.sh).
_try /bin/mkdir -p /etc/amnezia/amneziawg
if [ -e /etc/amnezia/amneziawg ]; then
    _try /bin/chown -R wiregate:wiregate /etc/amnezia/amneziawg
    _try /bin/chmod 755 /etc/amnezia/amneziawg
fi

# /WireGate/iptable-rules: shipped read-only via COPY, but bind-mountable
# at runtime; ensure wiregate owns it either way.
if [ -e /WireGate/iptable-rules ]; then
    _try /bin/chown -R wiregate:wiregate /WireGate/iptable-rules
    _try /bin/chmod -R 755 /WireGate/iptable-rules
fi

if [ -n "$_perm_failures" ]; then
    printf '%s\n' "[WIREGATE] WARNING: failed to fix ownership/permissions on:" >&2
    printf '%b' "$_perm_failures" >&2
    printf '%s\n' "[WIREGATE] Container root cannot chown these host bind mounts" \
        "(userns-remap / rootless Docker / restricted CAP_CHOWN)." >&2
    printf '%s\n' "[WIREGATE] Remediation on the Docker host:" \
        "sudo chown -R 1001:1001 configs/ && chmod -R u+rwX configs/" >&2
fi
