#!/bin/sh
set -euo pipefail
# Create the /etc/amnezia/amneziawg/<basename> symlink that points at
# /etc/wireguard/<basename>.  Replaces `sudo ln -s "$file"
# /etc/amnezia/amneziawg/` in wiregate.sh, which used to grant wiregate
# unconstrained `sudo ln`.
#
# Argument is a basename only.  Both source and destination are pinned
# inside this script so the sudoers grant cannot be repurposed.
. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 1 ]; then
    printf 'usage: %s <basename>\n' "$(basename "$0")" >&2
    exit 2
fi

basename=$1

if ! reject_path_like_basename "$basename"; then
    printf '%s: refusing path-like basename: %s\n' "$(basename "$0")" "$basename" >&2
    exit 2
fi

if ! matches_regex "$basename" '[A-Za-z0-9][A-Za-z0-9_.-]{0,62}'; then
    printf '%s: basename %s does not match ^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$\n' \
        "$(basename "$0")" "$basename" >&2
    exit 2
fi

src="/etc/wireguard/$basename"
dest_dir="/etc/amnezia/amneziawg"
dest="$dest_dir/$basename"

if [ ! -e "$src" ]; then
    printf '%s: source %s does not exist\n' "$(basename "$0")" "$src" >&2
    exit 1
fi

resolved=$(resolve_and_verify_prefix "$src" "/etc/wireguard") || exit 1

mkdir -p "$dest_dir"
/bin/ln -sf "$src" "$dest"

# wg-quick/awg-quick resolve relative PreUp/PostUp hooks against their cwd.
# Keep ./iptable-rules/... working from both config directories. Done here
# (as root) because /etc/amnezia is not writable by the wiregate user.
if [ -d /WireGate/iptable-rules ]; then
    /bin/ln -sfn /WireGate/iptable-rules /etc/wireguard/iptable-rules
    /bin/ln -sfn /WireGate/iptable-rules "$dest_dir/iptable-rules"
fi
