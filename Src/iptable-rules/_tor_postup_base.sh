#!/bin/bash
# Shared tor-postup logic — sourced by role-specific tor-postup.sh scripts.
# Expects: WIREGUARD_INTERFACE, WIREGUARD_LAN, MASQUERADE_INTERFACE, DNS_SERVER, CHAIN_NAME

PROXY="$(ip -4 addr show scope global | awk '/inet /{print $2}' | cut -d/ -f1 | head -n1)"
PROXY_PORT=59040

# Create a custom chain for WireGuard Tor rules
iptables -N $CHAIN_NAME
iptables -t nat -N $CHAIN_NAME

# Allow local loopback traffic
iptables -A $CHAIN_NAME -i lo -j ACCEPT
iptables -A $CHAIN_NAME -o lo -j ACCEPT

# Allow new incoming traffic on WireGuard interface
iptables -A $CHAIN_NAME -i $WIREGUARD_INTERFACE -s $WIREGUARD_LAN -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT

# Redirect remaining TCP traffic to the proxy
iptables -t nat -A PREROUTING -i $WIREGUARD_INTERFACE -p tcp -j DNAT --to-destination $PROXY:$PROXY_PORT

# Redirect remaining UDP traffic to the proxy
iptables -t nat -A PREROUTING -i $WIREGUARD_INTERFACE -p udp -j DNAT --to-destination $PROXY:$PROXY_PORT

# Allow new outgoing TCP connections
iptables -A $CHAIN_NAME -o $MASQUERADE_INTERFACE -p tcp --tcp-flags FIN,SYN,RST,ACK SYN -m state --state NEW -j ACCEPT

# Redirect specific network ranges to the proxy
iptables -t nat -A $CHAIN_NAME -d 10.192.0.0/10 -p tcp -m tcp -j DNAT --to-destination $PROXY:$PROXY_PORT

# Accept established outgoing traffic
iptables -A $CHAIN_NAME -m state --state ESTABLISHED -j ACCEPT

# Drop invalid packets
iptables -A $CHAIN_NAME -m conntrack --ctstate INVALID -j DROP
iptables -A $CHAIN_NAME -m state --state INVALID -j DROP

# Exclude private network ranges from NAT
for NET in 127.0.0.0/8 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 0.0.0.0/8 100.64.0.0/10 169.254.0.0/16 192.0.0.0/24 \
           192.0.2.0/24 192.88.99.0/24 198.18.0.0/15 198.51.100.0/24 203.0.113.0/24 224.0.0.0/4 240.0.0.0/4 \
           255.255.255.255/32; do
  iptables -t nat -A $CHAIN_NAME -d $NET -j RETURN
done

# Allow loopback traffic to bypass NAT
iptables -t nat -A $CHAIN_NAME -o lo -j RETURN

# Link the custom chain to INPUT, OUTPUT, and FORWARD chains
iptables -A INPUT -j $CHAIN_NAME
iptables -A OUTPUT -j $CHAIN_NAME
iptables -A FORWARD -j $CHAIN_NAME

# Drop invalid TCP FIN/ACK and RST/ACK packets not from loopback.
# Skipped in TESTING_MODE: proxied dashboard traffic (docker publish :6060) is
# not loopback and these rules break TLS handshakes from the test host.
tor_drop_invalid_tcp_acks() {
    local chain="${1:-OUTPUT}"
    if [[ "${TESTING_MODE:-}" == "true" ]]; then
        return 0
    fi
    if [ -f /WireGate/.testing_mode ]; then
        return 0
    fi
    iptables -A "$chain" ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,FIN ACK,FIN -j DROP
    iptables -A "$chain" ! -o lo ! -d 127.0.0.1 ! -s 127.0.0.1 -p tcp --tcp-flags ACK,RST ACK,RST -j DROP
}
