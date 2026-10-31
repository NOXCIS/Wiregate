#!/bin/sh
# TESTING_MODE helper: refresh tor-postup templates from the image-ro copy
# (pf_conf volume can stale them) and remove RST/FIN drops that break docker
# port-published dashboard access from the test host.
set -euo pipefail

if [ "$#" -ne 0 ]; then
    printf '%s: takes no arguments (got %d)\n' "$(basename "$0")" "$#" >&2
    exit 2
fi

RO_ROOT="/WireGate/iptable-rules-ro"
LIVE_ROOT="/WireGate/iptable-rules"

if [ -d "$RO_ROOT" ]; then
    for rel in \
        _tor_postup_base.sh \
        Guest/tor-postup.sh \
        Admins/tor-postup.sh \
        Members/tor-postup.sh; do
        src="${RO_ROOT}/${rel}"
        dst="${LIVE_ROOT}/${rel}"
        if [ -f "$src" ]; then
            cat "$src" > "$dst"
            /bin/chmod +x "$dst"
        fi
    done
fi

scrub_rule() {
    local chain="$1"
    local flags="$2"
  local match="$3"
    while sudo /usr/sbin/iptables -D "$chain" ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 \
        -p tcp --tcp-flags "$flags" "$match" -j DROP 2>/dev/null; do :; done
}

scrub_chain() {
    local chain="$1"
    scrub_rule "$chain" "ACK,FIN" "ACK,FIN"
    scrub_rule "$chain" "FIN,ACK" "FIN,ACK"
    scrub_rule "$chain" "ACK,RST" "ACK,RST"
    scrub_rule "$chain" "RST,ACK" "RST,ACK"
}

for chain in OUTPUT ADMIN_RULES GUEST_RULES MEMBERS_RULES; do
    scrub_chain "$chain"
done
