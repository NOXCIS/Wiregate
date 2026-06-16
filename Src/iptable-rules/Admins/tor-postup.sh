#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License
WIREGUARD_INTERFACE=ADMINS
WIREGUARD_LAN=10.0.0.1/24
MASQUERADE_INTERFACE=eth0
DNS_SERVER=1.1.1.1
CHAIN_NAME="ADMIN_RULES"

_SCRIPT="${BASH_SOURCE[0]:-$0}"
SCRIPT_DIR="${_SCRIPT%/*}"

# DNS Redirection for UDP traffic (must be before base's proxy DNAT)
iptables -t nat -A PREROUTING -i $WIREGUARD_INTERFACE -p udp -m multiport --dports 53,853 -j DNAT --to-destination $DNS_SERVER:53

# Exclude private address ranges from proxy (must be before base's proxy DNAT)
for NET in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16; do
  iptables -t nat -A PREROUTING -i $WIREGUARD_INTERFACE -d $NET -j RETURN
done

source "$SCRIPT_DIR/../_tor_postup_base.sh"

# Masquerade WireGuard LAN traffic going out of the specified interface
iptables -t nat -I POSTROUTING -o $MASQUERADE_INTERFACE -j MASQUERADE -s $WIREGUARD_LAN

# Drop invalid TCP FIN/ACK and RST/ACK packets not from loopback
iptables -A $CHAIN_NAME ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,FIN ACK,FIN -j DROP
iptables -A $CHAIN_NAME ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,RST ACK,RST -j DROP
