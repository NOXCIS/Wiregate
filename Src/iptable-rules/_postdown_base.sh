#!/bin/bash
# Shared postdown logic — sourced by role-specific postdown.sh scripts.
# Expects: WIREGUARD_INTERFACE, WIREGUARD_LAN, MASQUERADE_INTERFACE, CHAIN_NAME

iptables -t nat -D POSTROUTING -o $MASQUERADE_INTERFACE -j MASQUERADE -s $WIREGUARD_LAN

# Remove and delete the WIREGUARD_wg0 chain
iptables -D FORWARD -j $CHAIN_NAME
iptables -F $CHAIN_NAME
iptables -X $CHAIN_NAME
