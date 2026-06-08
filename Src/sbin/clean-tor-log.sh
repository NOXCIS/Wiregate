#!/bin/sh
set -euo pipefail
# Remove the Tor circuit-refresh rotating log.  Replaces a `sudo rm -r
# ./log/tor_circuit_refresh_log.txt` call in wiregate.sh that needed
# elevation only because earlier startup code created the file as root.
#
# The path is hardcoded; takes no arguments.
if [ "$#" -ne 0 ]; then
    printf '%s: takes no arguments (got %d)\n' "$(basename "$0")" "$#" >&2
    exit 2
fi

target="/WireGate/log/tor_circuit_refresh_log.txt"
/bin/rm -f "$target"
