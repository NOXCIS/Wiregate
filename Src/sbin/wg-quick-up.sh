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
#   For AmneziaWG without a kernel module, the fallback starts
#   amneziawg-go in userspace before applying the config.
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

awg_conf_path="/etc/amnezia/amneziawg"
hook_cwd="$wg_conf_path"
if [ "$variant" = "awg" ]; then
    hook_cwd="$awg_conf_path"
fi

# Determine which tools to use
case "$variant" in
    wg)  QUICK_CMD="/usr/bin/wg-quick";  WG_CMD="wg"  ;;
    awg) QUICK_CMD="/usr/bin/awg-quick"; WG_CMD="awg" ;;
esac

# setconf input: strip wg-quick-only keys (SaveConfig, Address, ...) but keep I1-I5.
write_setconf_file() {
    _target=$1
    if (cd "$hook_cwd" && "$QUICK_CMD" strip "$iface" > "$_target" 2>/dev/null); then
        return 0
    fi
    awk '
        /^\[Interface\]/ { section = "interface"; print; next }
        /^\[Peer\]/ { section = "peer"; print; next }
        section == "interface" && $0 ~ /^[[:space:]]*(Address|DNS|SaveConfig|PostUp|PostDown|PreUp|PreDown|Table|MTU)[[:space:]]*=/ { next }
        { print }
    ' "$resolved" > "$_target"
}

# Try wg-quick first; fall back to direct setup for container environments
# where resolvconf or sysctl may not be available.
if err_output=$(cd "$hook_cwd" && "$QUICK_CMD" up "$iface" 2>&1); then
    # Verify the interface actually came up (awg-quick may return 0
    # even when the kernel module is absent and amneziawg-go hasn't
    # created the interface yet).
    if ip link show dev "$iface" >/dev/null 2>&1; then
        exit 0
    fi
    # Interface not present — fall through to the direct-setup path
    # (the error message contains 'amneziawg-go' which matches the
    # grep pattern below).
    err_output="amneziawg-go userspace interface not ready"
fi

# wg-quick failed — work around container / setconf issues we can handle here.
#
# "File exists" is a route collision, not a configuration error: mesh peers put
# single-host AllowedIPs routes for the same tunnel addresses on every member
# interface, and only one interface can own a given prefix in the main table.
# wg-quick aborts (and deletes the interface) on the second add; the direct
# setup path below installs the interface and applies routes best-effort, so
# the remaining members still come up and peer handshakes work.
if printf '%s' "$err_output" | grep -qiE \
    'resolvconf|init system|src_valid_mark|permission denied|Missing WireGuard|Unknown device type|Protocol not supported|amneziawg-go|Message too large|Segmentation fault|Configuration parsing error|Line unrecognized|world accessible|RTNETLINK answers: File exists|Address already in use'; then
    printf '%s: %s-quick failed, using direct setup (%s)\n' \
        "$(basename "$0")" "$variant" \
        "$(printf '%s' "$err_output" | head -1)" >&2

    printf '[*] Bringing up %s via direct setup\n' "$iface" >&2

    address=$(awk -F'=' '/^[[:space:]]*Address[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")
    mtu=$(awk -F'=' '/^[[:space:]]*MTU[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")
    [ -z "$mtu" ] && mtu=1420

    if [ "$variant" = "awg" ]; then
        # Try loading the kernel module (sudoers already grants modprobe
        # for amneziawg).  This may have already been done at startup by
        # wiregate.sh, but re-attempt here in case wg-quick-up.sh is called
        # independently (e.g. health-check repair or manual recovery).
        sudo /sbin/modprobe amneziawg 2>/dev/null || true
        if ! ip link add dev "$iface" type amneziawg 2>/dev/null; then
            if command -v /usr/bin/amneziawg-go >/dev/null 2>&1; then
                printf '%s: kernel amneziawg unavailable, starting amneziawg-go userspace\n' \
                    "$(basename "$0")" >&2
                /usr/bin/amneziawg-go "$iface" >/dev/null 2>&1 &
                i=0
                while [ "$i" -lt 25 ]; do
                    if ip link show dev "$iface" >/dev/null 2>&1; then
                        break
                    fi
                    i=$((i + 1))
                    sleep 0.2
                done
                if ! ip link show dev "$iface" >/dev/null 2>&1; then
                    printf '%s: amneziawg-go did not create interface %s\n' \
                        "$(basename "$0")" "$iface" >&2
                    exit 1
                fi
            else
                printf '%s: neither kernel amneziawg nor amneziawg-go is available\n' \
                    "$(basename "$0")" >&2
                exit 1
            fi
        fi
    else
        ip link add dev "$iface" type wireguard 2>/dev/null || true
    fi

    setconf_file="/tmp/wg-setconf-${iface}.$$"
    trap 'rm -f "$setconf_file"' EXIT INT HUP TERM
    write_setconf_file "$setconf_file"
    setconf_ok=0
    if "$WG_CMD" setconf "$iface" "$setconf_file"; then
        setconf_ok=1
    elif [ "$variant" = "awg" ]; then
        # awg setconf (especially v1.0.20210914) may segfault when the
        # config contains tagged CPS blobs (I1–I5).  Retry once with
        # those lines stripped so Jc/S/H obfuscation is preserved.
        printf '%s: %s setconf failed, retrying without I1-I5 CPS parameters\n' \
            "$(basename "$0")" "$WG_CMD" >&2
        awk '!/^[[:space:]]*I[1-5][[:space:]]*=/' "$setconf_file" \
            > "${setconf_file}.stripped"
        if "$WG_CMD" setconf "$iface" "${setconf_file}.stripped"; then
            setconf_ok=1
        fi
        rm -f "${setconf_file}.stripped"
    fi
    if [ "$setconf_ok" -eq 0 ]; then
        printf '%s: %s setconf failed after direct setup\n' "$(basename "$0")" "$WG_CMD" >&2
        exit 1
    fi
    rm -f "$setconf_file"
    trap - EXIT INT HUP TERM

    old_ifs="$IFS"
    IFS=','
    for addr in $address; do
        addr=$(printf '%s' "$addr" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
        [ -n "$addr" ] && ip address add "$addr" dev "$iface" 2>/dev/null || true
    done
    IFS="$old_ifs"

    ip link set mtu "$mtu" dev "$iface" 2>/dev/null || true
    ip link set up dev "$iface"

    awk -F'=' '/^[[:space:]]*AllowedIPs[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2}' "$resolved" | while read -r allowed_ips; do
        old_ifs="$IFS"
        IFS=','
        for net in $allowed_ips; do
            net=$(printf '%s' "$net" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
            [ -n "$net" ] && ip route add "$net" dev "$iface" 2>/dev/null || true
        done
        IFS="$old_ifs"
    done

    postup=$(awk -F'=' '/^[[:space:]]*PostUp[[:space:]]*=/{gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2; exit}' "$resolved")
    if [ -n "$postup" ]; then
        # Run hook script through the constrained sudo helper which
        # validates the path under /WireGate/iptable-rules/ and runs
        # `sh -n` before execution.  This replaces the legacy `eval`
        # that would execute arbitrary shell content as root.
        if ! sudo /WireGate/sbin/run-wg-hook.sh "$postup"; then
            printf '%s: PostUp hook failed after direct setup\n' "$(basename "$0")" >&2
            exit 1
        fi
    fi

    exit 0
fi

printf '%s\n' "$err_output" >&2
exit 1
