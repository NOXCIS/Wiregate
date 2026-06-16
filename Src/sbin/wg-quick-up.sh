#!/bin/sh
set -euo pipefail
# Bring up a WireGuard or AmneziaWG interface via wg-quick / awg-quick.
# Replaces the `secure_exec wg-quick up <iface>` and
# `secure_exec awg-quick up <iface>` calls in wiregate.sh, which used
# unscoped `sudo wg-quick` / `sudo awg-quick` underneath the wrapper.
#
# Usage: wg-quick-up.sh <wg|awg> <interface-name>
#
# The interface name is validated against ^[A-Za-z][A-Za-z0-9_-]{0,14}$
# to match Linux interface-name limits and the wiregate config layout
# (ADMINS, MEMBERS, GUESTS, LANP2P, etc.).
#
# Container support:
#   When running inside Docker containers, wg-quick may fail because
#   resolvconf cannot detect an init system (common non-fatal issue)
#   or because sysctl net.ipv4.conf.all.src_valid_mark is read-only.
#   This script detects those failures and falls back to direct
#   `wg setconf` + `ip` commands, skipping DNS setup entirely.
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

# Verify the corresponding config exists in ${WGD_CONF_PATH} and resolves
# back into ${WGD_CONF_PATH} (no symlink escape).
wg_conf_path="${WGD_CONF_PATH:-/etc/wireguard}"
conf="${wg_conf_path}/${iface}.conf"
if [ ! -f "$conf" ]; then
    printf '%s: %s does not exist\n' "$(basename "$0")" "$conf" >&2
    exit 1
fi
resolved=$(resolve_and_verify_prefix "$conf" "$wg_conf_path") || exit 1

# Determine which tools to use
case "$variant" in
    wg)  QUICK_CMD="/usr/bin/wg-quick";  WG_CMD="wg"  ;;
    awg) QUICK_CMD="/usr/bin/awg-quick"; WG_CMD="awg" ;;
esac

# Try wg-quick first; fall back to direct setup for container environments
# where resolvconf or sysctl may not be available.
if err_output=$("$QUICK_CMD" up "$iface" 2>&1); then
    exit 0
fi

# wg-quick failed — check if the failure is a container-environment issue
# we can work around (missing resolvconf, sysctl permission denied, etc.)
if printf '%s' "$err_output" | grep -qiE 'resolvconf|init system|src_valid_mark|permission denied'; then
    printf '%s: wg-quick failed (container environment detected), using direct setup\n' \
        "$(basename "$0")" >&2
    printf '%s: wg-quick stderr:\n' "$(basename "$0")" >&2
    printf '%s\n' "$err_output" >&2

    # ── Direct WireGuard setup (container-friendly, skips DNS) ─────────
    printf '[*] Bringing up %s via direct setup\n' "$iface" >&2

    # Parse Address from config (may be comma-separated, e.g. "10.0.0.1/24, fd00::1/64")
    address=$(awk -F'=' '/^[[:space:]]*Address[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")

    # Parse MTU (default 1420 for WireGuard)
    mtu=$(awk -F'=' '/^[[:space:]]*MTU[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")
    [ -z "$mtu" ] && mtu=1420

    # Parse FwMark (optional, for routing policy)
    fwmark=$(awk -F'=' '/^[[:space:]]*FwMark[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")

    # Create WireGuard interface (ignore error if already exists)
    ip link add dev "$iface" type wireguard 2>/dev/null || true

    # Apply WireGuard config (keys, peers, etc.)
    "$WG_CMD" setconf "$iface" "$resolved"

    # Add IP addresses
    old_ifs="$IFS"
    IFS=','
    for addr in $address; do
        addr=$(printf '%s' "$addr" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
        [ -n "$addr" ] && ip address add "$addr" dev "$iface" 2>/dev/null || true
    done
    IFS="$old_ifs"

    # Set MTU and bring up
    ip link set mtu "$mtu" dev "$iface" 2>/dev/null || true
    ip link set up dev "$iface"

    # Add routes for each peer's AllowedIPs
    awk -F'=' '/^[[:space:]]*AllowedIPs[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2}' "$resolved" | while read -r allowed_ips; do
        old_ifs="$IFS"
        IFS=','
        for net in $allowed_ips; do
            net=$(printf '%s' "$net" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
            [ -n "$net" ] && ip route add "$net" dev "$iface" 2>/dev/null || true
        done
        IFS="$old_ifs"
    done

    # wg-quick normally runs PostUp here; the direct-setup fallback skips it.
    postup=$(awk -F'=' '/^[[:space:]]*PostUp[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")
    if [ -n "$postup" ]; then
        if ! (cd "$wg_conf_path" && eval "$postup"); then
            printf '%s: PostUp hook failed after direct setup\n' "$(basename "$0")" >&2
            exit 1
        fi
    fi

    exit 0
fi

# Not a container issue — propagate the original error
printf '%s\n' "$err_output" >&2
exit 1
