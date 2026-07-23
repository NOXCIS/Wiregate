#!/bin/sh
set -euo pipefail
# Apply safe permissions to the WireGuard configuration directory:
#   755 on directories, 600 on *.conf files, 644 on other files.
# Prevents "world accessible" warnings from wg-quick / awg-quick.
# Replaces `sudo chmod -R 755 ${WGD_CONF_PATH}/` in
# wiregate.sh::run_pre_install_setup.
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

# Set directories to 755 so they are traversable, and config files
# (private keys, preshared keys, CPS parameters) to 600 so wg-quick
# / awg-quick do not emit "world accessible" warnings or reject the
# config.  Other files (if any) get 644.
find "$resolved" -type d -exec /bin/chmod 755 {} + 2>/dev/null || true
find "$resolved" -type f -name '*.conf' -exec /bin/chmod 600 {} + 2>/dev/null || true
find "$resolved" -type f ! -name '*.conf' -exec /bin/chmod 644 {} + 2>/dev/null || true
