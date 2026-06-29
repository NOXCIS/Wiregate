#!/bin/sh
set -euo pipefail
# Atomically publish WireGate-authored Tor configs into /etc/tor with tor ownership.
# Invoked via sudo by the wiregate user; arguments are constrained by sudoers.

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
# Nuitka non-root images remove /bin/cp; use cat to copy.
tmp="${DEST}.tmp.$$"
cat "$SRC" > "$tmp"
/bin/chown tor:tor "$tmp"
/bin/chmod 0640 "$tmp"
/bin/mv -f "$tmp" "$DEST"

# Verify the published file actually contains the auth-config lines that
# wiregate.sh just wrote into SRC. This catches silent failures of the
# atomic-rename (e.g. if /bin/mv or /bin/chown go missing in a future
# image-minimisation pass) which would otherwise leave a stale torrc in
# DEST and make vanguards / torflux / healthcheck fail to authenticate
# with no obvious cause. We use `grep` rather than a full file diff
# because `cmp`/`diff` are not present in the minimal Nuitka image.
#
# Three auth lines are required:
#   `CookieAuthentication 1` enables the auth method,
#   `CookieAuthFile <path>` pins the cookie location so all clients
#       (including PROTOCOLINFO-driven discovery) agree on the path,
#   `CookieAuthFileGroupReadable 1` lets non-root members of group `tor`
#       (notably the `wiregate` user used by Docker HEALTHCHECK) read the
#       cookie. Missing this would silently regress unprivileged callers
#       to permission-denied even though the auth method is configured.
for line_pattern in \
    '^CookieAuthentication[[:space:]]+1' \
    '^CookieAuthFile[[:space:]]+' \
    '^CookieAuthFileGroupReadable[[:space:]]+1' \
    '^DataDirectoryGroupReadable[[:space:]]+1' \
; do
    expected=$(grep -E "$line_pattern" "$SRC" | /bin/head -n1 || true)
    if [ -z "$expected" ]; then
        printf '%s: source %s is missing %s line\n' "$(basename "$0")" "$SRC" "$line_pattern" >&2
        exit 1
    fi
    if ! grep -qF -- "$expected" "$DEST"; then
        printf '%s: published %s does not contain expected %s (publish failed silently?)\n' "$(basename "$0")" "$DEST" "$line_pattern" >&2
        exit 1
    fi
done
