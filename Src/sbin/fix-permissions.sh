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

# /WireGate/{db,log,SSL_CERT}: runtime state, owned by wiregate.
/bin/chown -R wiregate:wiregate /WireGate/db /WireGate/log /WireGate/SSL_CERT 2>/dev/null || true
/bin/chmod -R 755 /WireGate/db /WireGate/log /WireGate/SSL_CERT 2>/dev/null || true

# /WireGate/dnscrypt: bind-mounted from host; reclaim for wiregate so the
# in-place `sed -i` toggling the SOCKS proxy can write a sibling tempfile.
/bin/chown -R wiregate:wiregate /WireGate/dnscrypt 2>/dev/null || true
/bin/chmod -R u+rwX /WireGate/dnscrypt 2>/dev/null || true

# /WireGate/master-key: bind-mounted from host; wiregate.sh writes master.conf here.
/bin/chown -R wiregate:wiregate /WireGate/master-key 2>/dev/null || true
/bin/chmod -R u+rwX /WireGate/master-key 2>/dev/null || true

# /etc/wireguard: wg-quick creates *.conf as root:root mode 0600; we
# need wiregate to be able to read/write its own configs.
/bin/chown -R wiregate:wiregate /etc/wireguard 2>/dev/null || true
/bin/chmod -R 775 /etc/wireguard 2>/dev/null || true

# /etc/amnezia/amneziawg: awg-quick cwd + entrypoint iptable-rules symlink;
# must be writable by wiregate (see link-awg-config.sh).
/bin/mkdir -p /etc/amnezia/amneziawg 2>/dev/null || true
/bin/chown -R wiregate:wiregate /etc/amnezia/amneziawg 2>/dev/null || true
/bin/chmod 755 /etc/amnezia/amneziawg 2>/dev/null || true

# /WireGate/iptable-rules: shipped read-only via COPY, but bind-mountable
# at runtime; ensure wiregate owns it either way.
/bin/chown -R wiregate:wiregate /WireGate/iptable-rules 2>/dev/null || true
/bin/chmod -R 755 /WireGate/iptable-rules 2>/dev/null || true
