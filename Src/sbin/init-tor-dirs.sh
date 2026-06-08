#!/bin/sh
set -euo pipefail
# Create Tor's data and log directories with the correct ownership and
# modes.  Replaces the two duplicated `sudo mkdir / chown / chmod` blocks
# that used to live in wiregate.sh::run_tor_flux and ::run_pre_start_setup,
# which together granted the wiregate user unconstrained `sudo mkdir`,
# `sudo chown`, `sudo chmod`.
#
# Idempotent; takes no arguments.  All paths are hardcoded so the sudoers
# grant cannot be repurposed.
if [ "$#" -ne 0 ]; then
    printf '%s: takes no arguments (got %d)\n' "$(basename "$0")" "$#" >&2
    exit 2
fi

# /WireGate/tor is the wiregate-authored staging area for torrc / dnstorrc.
/bin/mkdir -p /WireGate/tor
/bin/chown -R wiregate:wiregate /WireGate/tor
/bin/chmod 755 /WireGate/tor

# /etc/tor is the published location read by the tor daemon.  Tor itself
# rewrites files here as tor:tor mode 0640 on SAVECONF.  Directory mode
# 0755 lets group `tor` (wiregate is a member) traverse in.
/bin/mkdir -p /etc/tor
/bin/chmod 755 /etc/tor

# Tor data directory: tor must own it, group-readable so the wiregate
# user (member of group tor) can reach the cookie file at runtime.
/bin/mkdir -p /var/lib/tor /var/lib/tor/vanguards
/bin/chown -R tor:tor /var/lib/tor
/bin/chmod 750 /var/lib/tor
/bin/chmod 700 /var/lib/tor/vanguards

# Tor log directory: writable by tor, traversable by wiregate.
/bin/mkdir -p /var/log/tor
/bin/chown -R tor:tor /var/log/tor
/bin/chmod 755 /var/log/tor
