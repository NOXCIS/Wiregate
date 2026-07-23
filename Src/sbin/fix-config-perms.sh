#!/bin/sh
set -euo pipefail
# Fix ownership/mode of a single /etc/wireguard/<basename>.conf file after
# wg-quick has rewritten it as root:root mode 0600.  Replaces the unscoped
# `sudo chown` / `sudo chmod` calls in the per-config loop of entrypoint.sh.
#
# Argument is a *basename only* (no slashes, no traversal); the script
# rejects anything that does not match a strict regex so the sudoers grant
# (`wiregate ALL=(root) NOPASSWD: /WireGate/sbin/fix-config-perms.sh *`)
# can only ever touch files inside /etc/wireguard.
. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 1 ]; then
    printf 'usage: %s <basename.conf>\n' "$(basename "$0")" >&2
    exit 2
fi

basename=$1

if ! reject_path_like_basename "$basename"; then
    printf '%s: refusing path-like basename: %s\n' "$(basename "$0")" "$basename" >&2
    exit 2
fi

if ! matches_regex "$basename" '[A-Za-z0-9][A-Za-z0-9_.-]{0,62}\.conf'; then
    printf '%s: basename %s does not match ^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}\\.conf$\n' \
        "$(basename "$0")" "$basename" >&2
    exit 2
fi

target="/etc/wireguard/$basename"

if [ ! -e "$target" ]; then
    printf '%s: %s does not exist\n' "$(basename "$0")" "$target" >&2
    exit 1
fi

resolved=$(resolve_and_verify_prefix "$target" "/etc/wireguard") || exit 1

/bin/chown wiregate:wiregate "$resolved"
# Mode 600 prevents "world accessible" warnings from awg-quick
# while still allowing the wiregate user to read/write its own config.
/bin/chmod 600 "$resolved"
