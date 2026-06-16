#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License
WIREGUARD_INTERFACE=GUESTS
WIREGUARD_LAN=192.168.20.1/24
MASQUERADE_INTERFACE=eth0
DNS_SERVER=1.1.1.1
CHAIN_NAME="GUEST_RULES"

_SCRIPT="${BASH_SOURCE[0]:-$0}"
SCRIPT_DIR="${_SCRIPT%/*}"

# DNS Redirection for UDP traffic (must be before base's proxy DNAT)
iptables -t nat -A PREROUTING -i $WIREGUARD_INTERFACE -p udp -m multiport --dports 53,853 -j DNAT --to-destination $DNS_SERVER:53

source "$SCRIPT_DIR/../_tor_postup_base.sh"

# Block traffic between the WireGuard interface and itself
iptables -A $CHAIN_NAME -i $WIREGUARD_INTERFACE -s $WIREGUARD_LAN -d $WIREGUARD_LAN -j DROP

# Masquerade WireGuard LAN DNS Redirection
iptables -t nat -I POSTROUTING -o $MASQUERADE_INTERFACE -d 10.2.0.100 -p udp -m multiport --dports 53,853,443 -j MASQUERADE -s $WIREGUARD_LAN
iptables -t nat -I POSTROUTING -o $MASQUERADE_INTERFACE -d 10.2.0.100 -p tcp -m multiport --dports 53,853,443 -j MASQUERADE -s $WIREGUARD_LAN

# Drop invalid TCP FIN/ACK and RST/ACK packets not from loopback
iptables -A OUTPUT ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,FIN ACK,FIN -j DROP
iptables -A OUTPUT ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,RST ACK,RST -j DROP
