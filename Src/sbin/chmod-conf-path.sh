#!/bin/sh
set -euo pipefail
# Recursively chmod 755 the WireGuard configuration directory.  Replaces
# `sudo chmod -R 755 ${WGD_CONF_PATH}/` in wiregate.sh::run_pre_install_setup.
#
# The target is validated against an absolute-path whitelist so the
# sudoers grant cannot be repurposed.  Default target is /etc/wireguard;
# alternative paths must match ^/etc/wireguard(/[A-Za-z0-9._-]+)?$.
. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 0 ]; then
    printf '%s: takes no arguments (got %d)\n' "$(basename "$0")" "$#" >&2
    exit 2
fi

target=${WGD_CONF_PATH:-/etc/wireguard}

# Strip a single trailing slash so the regex below matches consistently.
target=${target%/}

if ! matches_regex "$target" '/etc/wireguard(/[A-Za-z0-9._-]+)?'; then
    printf '%s: WGD_CONF_PATH %s is outside the allowed prefix /etc/wireguard\n' \
        "$(basename "$0")" "$target" >&2
    exit 2
fi

if [ ! -d "$target" ]; then
    printf '%s: %s is not a directory\n' "$(basename "$0")" "$target" >&2
    exit 1
fi

resolved=$(resolve_and_verify_prefix "$target" "/etc/wireguard") || exit 1

/bin/chmod -R 755 "$resolved"
