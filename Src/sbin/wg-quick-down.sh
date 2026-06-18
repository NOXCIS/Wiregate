#!/bin/sh
set -euo pipefail
# Bring down a WireGuard or AmneziaWG interface via wg-quick / awg-quick.
# Mirror of wg-quick-up.sh; see that file for the rationale.
#
# Usage: wg-quick-down.sh <wg|awg> <interface-name>

. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 2 ]; then
    printf 'usage: %s <wg|awg> <interface-name>\n' "$(basename "$0")" >&2
    exit 2
fi

variant=$1
iface=$2

validate_wg_variant "$variant" || exit 2

if ! matches_regex "$iface" '[A-Za-z][A-Za-z0-9_-]{0,14}'; then
    printf '%s: interface name %s does not match ^[A-Za-z][A-Za-z0-9_-]{0,14}$\n' \
        "$(basename "$0")" "$iface" >&2
    exit 2
fi

wg_conf_path="${WGD_CONF_PATH:-/etc/wireguard}"
awg_conf_path="/etc/amnezia/amneziawg"
hook_cwd="$wg_conf_path"
if [ "$variant" = "awg" ]; then
    hook_cwd="$awg_conf_path"
fi

case "$variant" in
    wg)  cd "$hook_cwd" && exec /usr/bin/wg-quick  down "$iface" ;;
    awg) cd "$hook_cwd" && exec /usr/bin/awg-quick down "$iface" ;;
esac
