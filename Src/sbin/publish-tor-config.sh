#!/bin/sh
# Atomically publish WireGate-authored Tor configs into /etc/tor with tor ownership.
# Invoked via sudo by the wiregate user; arguments are constrained by sudoers.
set -eu

usage() {
    printf 'usage: %s main|dns\n' "$(basename "$0")" >&2
    exit 2
}

[ "${1-}" = "main" ] || [ "${1-}" = "dns" ] || usage

STAGE_DIR="/WireGate/tor"
PUBLISH_DIR="/etc/tor"

case "$1" in
    main)
        SRC="${STAGE_DIR}/torrc"
        DEST="${PUBLISH_DIR}/torrc"
        ;;
    dns)
        SRC="${STAGE_DIR}/dnstorrc"
        DEST="${PUBLISH_DIR}/dnstorrc"
        ;;
esac

if [ ! -f "$SRC" ]; then
    printf '%s: missing source %s\n' "$(basename "$0")" "$SRC" >&2
    exit 1
fi

mkdir -p "$PUBLISH_DIR"
# Avoid Alpine's /usr/bin/install (busybox symlink); final image is BusyBox-free on /bin.
tmp="${DEST}.tmp.$$"
/bin/cp "$SRC" "$tmp"
/bin/chown tor:tor "$tmp"
/bin/chmod 0640 "$tmp"
/bin/mv -f "$tmp" "$DEST"
