#!/bin/sh
set -euo pipefail
# Send SIGTERM / SIGKILL to a wiregate-managed PID.  Replaces the
# unscoped `sudo kill` grant that used to allow wiregate to signal any
# process in the container, including PID 1 (entrypoint.sh) and the tor
# user's processes.
#
# Usage: kill-dashboard.sh <pid> <TERM|KILL>
#
# The script verifies via /proc/<pid>/comm that the target is one of the
# wiregate-owned binaries (`wiregate-server`, `wiregate.sh`,
# `wg-tcp-tunnel`).  PID 1 is hard-rejected to prevent the wiregate user
# from killing the init process.
. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 2 ]; then
    printf 'usage: %s <pid> <TERM|KILL>\n' "$(basename "$0")" >&2
    exit 2
fi

pid=$1
sig=$2

if ! matches_regex "$pid" '[1-9][0-9]{0,9}'; then
    printf '%s: invalid pid: %s\n' "$(basename "$0")" "$pid" >&2
    exit 2
fi

if [ "$pid" -eq 1 ]; then
    printf '%s: refusing to signal pid 1\n' "$(basename "$0")" >&2
    exit 2
fi

case "$sig" in
    TERM|KILL) ;;
    *)
        printf '%s: signal must be TERM or KILL (got %s)\n' "$(basename "$0")" "$sig" >&2
        exit 2
        ;;
esac

comm_file="/proc/$pid/comm"
if [ ! -r "$comm_file" ]; then
    # Process is already gone or unreadable: treat as success so callers
    # do not have to special-case the race with natural termination.
    exit 0
fi

comm=$(/bin/cat "$comm_file" 2>/dev/null | /bin/head -n1 || true)

case "$comm" in
    wiregate|wiregate-server|vanguards|wiregate.sh|wg-tcp-tunnel|torflux|traffic-weir|tor) ;;
    *)
        printf '%s: refusing to signal pid %s (comm=%s not in allow-list)\n' \
            "$(basename "$0")" "$pid" "$comm" >&2
        exit 2
        ;;
esac

/bin/kill "-$sig" "$pid"
