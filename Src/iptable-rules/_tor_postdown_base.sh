#!/bin/bash
# Shared tor-postdown logic — sourced by role-specific tor-postdown.sh scripts.
# Expects: CHAIN_NAME

# Flush the custom chain rules
iptables -F $CHAIN_NAME
iptables -t nat -F $CHAIN_NAME

# Delete the custom chain
iptables -X $CHAIN_NAME
iptables -t nat -X $CHAIN_NAME
