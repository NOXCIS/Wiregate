#!/bin/sh
set -euo pipefail
# Scoped ip helper — replaces bare `sudo ip` for addr operations.
# Reuses the shared validation library under /WireGate/sbin/lib/common.sh.
#
# Usage: ip-netlink.sh <subcommand> [args...]
#
# Subcommands:
#   addr-show  <iface>         ip addr show <iface>
#   addr-flush <iface>         ip -6 addr flush dev <iface>
#   addr-add   <iface> <addr>  ip addr add <addr> dev <iface>  (auto -6 for v6)
#
# Every subcommand validates the interface name against the same
# regex used by the wg-quick helpers.  addr-add additionally
# validates the address with a basic IPv4/IPv6 pattern check.
. /WireGate/sbin/lib/common.sh

usage() {
    printf 'usage: %s addr-show <iface>\n' "$(basename "$0")" >&2
    printf '       %s addr-flush <iface>\n' "$(basename "$0")" >&2
    printf '       %s addr-add <iface> <addr>\n'  "$(basename "$0")" >&2
    exit 2
}

# ---------------------------------------------------------------------------
# is_valid_ip — basic IPv4 / IPv6 format guard.
# ---------------------------------------------------------------------------
is_valid_ip() {
    _addr=$1
    case "$_addr" in
        *:*)
            # IPv6: 1-8 colon-separated hex groups, optional trailing ::,
            # optional CIDR prefix (e.g. /64).
            printf '%s' "$_addr" | grep -Eq \
                '^[0-9a-fA-F:]{2,39}(/[0-9]{1,3})?$' || return 1
            # Blacklist a bare "::" (too permissive)
            [ "$_addr" = "::" ] && return 1
            ;;
        *.*)
            # IPv4 dotted-decimal with optional /prefix
            printf '%s' "$_addr" | grep -Eq \
                '^([0-9]{1,3}\.){3}[0-9]{1,3}(/[0-9]{1,2})?$' || return 1
            ;;
        *)
            return 1
            ;;
    esac
    return 0
}

if [ "$#" -lt 1 ]; then
    usage
fi

subcommand=$1
shift

case "$subcommand" in
    addr-show)
        if [ "$#" -ne 1 ]; then
            usage
        fi
        iface=$1
        if ! matches_regex "$iface" '[A-Za-z][A-Za-z0-9_-]{0,14}'; then
            printf '%s: invalid interface name %s\n' "$(basename "$0")" "$iface" >&2
            exit 2
        fi
        exec ip addr show "$iface"
        ;;

    addr-flush)
        if [ "$#" -ne 1 ]; then
            usage
        fi
        iface=$1
        if ! matches_regex "$iface" '[A-Za-z][A-Za-z0-9_-]{0,14}'; then
            printf '%s: invalid interface name %s\n' "$(basename "$0")" "$iface" >&2
            exit 2
        fi
        exec ip -6 addr flush dev "$iface"
        ;;

    addr-add)
        if [ "$#" -ne 2 ]; then
            usage
        fi
        iface=$1
        addr=$2
        if ! matches_regex "$iface" '[A-Za-z][A-Za-z0-9_-]{0,14}'; then
            printf '%s: invalid interface name %s\n' "$(basename "$0")" "$iface" >&2
            exit 2
        fi
        if ! is_valid_ip "$addr"; then
            printf '%s: invalid address %s\n' "$(basename "$0")" "$addr" >&2
            exit 2
        fi
        # Auto-detect IPv6 and pass -6
        case "$addr" in
            *:*) exec ip -6 addr add "$addr" dev "$iface" ;;
            *)   exec ip addr add "$addr" dev "$iface" ;;
        esac
        ;;

    *)
        printf '%s: unknown subcommand %s\n' "$(basename "$0")" "$subcommand" >&2
        usage
        ;;
esac
