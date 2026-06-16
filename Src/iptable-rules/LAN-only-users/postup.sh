#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License
WIREGUARD_INTERFACE=LANP2P
WIREGUARD_LAN=172.16.0.1/24
MASQUERADE_INTERFACE=eth0

_SCRIPT="${BASH_SOURCE[0]:-$0}"
SCRIPT_DIR="${_SCRIPT%/*}"
source "$SCRIPT_DIR/../_postup_base.sh"

# Accept on connections to peers of LAN zone only
iptables -A $CHAIN_NAME -s $WIREGUARD_LAN -i $WIREGUARD_INTERFACE -d $WIREGUARD_LAN -j ACCEPT

# Drop everything else coming through the Wireguard interface
iptables -A $CHAIN_NAME -i $WIREGUARD_INTERFACE -j DROP

# Return to FORWARD chain
iptables -A $CHAIN_NAME -j RETURN
