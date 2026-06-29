#!/bin/sh
set -euo pipefail
# Read the live Tor config (/etc/tor/torrc or /etc/tor/dnstorrc) on behalf of
# the unprivileged dashboard.
#
# Why this exists:
#   The dashboard runs as the `wiregate` user and needs to display *what Tor
#   is actually running* (including vanguards' SAVECONF-applied HSLayer2Nodes
#   / HSLayer3Nodes / NumEntryGuards / NumDirectoryGuards lines). Tor itself
#   rewrites the live torrc with mode 0600 after every SAVECONF call, so the
#   `wiregate` user cannot read the file directly even when it is in group
#   `tor`. Granting `sudo /bin/cat /etc/tor/torrc` would work but `/bin/cat`
#   is unconstrained: with that rule alone, an attacker holding only
#   wiregate's credentials could `sudo cat /etc/shadow`. This helper limits
#   the read surface to exactly two files and exits non-zero for anything
#   else, so the corresponding sudoers entry remains principle-of-least-
#   privilege:
#
#     wiregate ALL=(root) NOPASSWD: \
#         /WireGate/sbin/cat-tor-config.sh main, \
#         /WireGate/sbin/cat-tor-config.sh dns
#
# Behaviour:
#   - Argument is strictly `main` or `dns`. Anything else exits 2.
#   - Output is the raw file contents to stdout. Errors go to stderr.
#   - If the file is missing (early boot, before Tor has started), exits 1
#     with a diagnostic line on stderr; the caller is expected to fall back
#     to the staged template.
. /WireGate/sbin/lib/common.sh

usage() {
    printf 'usage: %s main|dns\n' "$(basename "$0")" >&2
    exit 2
}

[ "${1-}" = "main" ] || [ "${1-}" = "dns" ] || usage

case "$1" in
    main) FILE="/etc/tor/torrc" ;;
    dns)  FILE="/etc/tor/dnstorrc" ;;
esac

if [ ! -f "$FILE" ]; then
    printf '%s: %s does not exist\n' "$(basename "$0")" "$FILE" >&2
    exit 1
fi

# Resolve the path and verify it is still under /etc/tor/ to close the
# TOCTOU window between a symlink check and the read.
RESOLVED=$(resolve_and_verify_prefix "$FILE" "/etc/tor") || exit 1
# The generic prefix check above accepts any /etc/tor/*; further constrain
# to the two allowed files for defence in depth.
case "$RESOLVED" in
    /etc/tor/torrc|/etc/tor/dnstorrc) ;;
    *)
        printf '%s: refusing to read %s (resolved to %s, not in allow-list)\n' \
            "$(basename "$0")" "$FILE" "$RESOLVED" >&2
        exit 1
        ;;
esac

exec /bin/cat "$RESOLVED"
