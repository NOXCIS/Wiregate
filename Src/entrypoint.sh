#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License

# Use restricted shell for secure command execution
secure_exec() {
    /WireGate/restricted_shell.sh "$@"
}

# Trap signals and call the stop_service function
trap 'stop_service' SIGTERM SIGINT SIGQUIT


dashes='------------------------------------------------------------'
equals='============================================================'
dnscrypt_conf=./dnscrypt/dnscrypt-proxy.toml




stop_service() {
  printf "%s\n" "$equals"  
  echo "[WIREGATE] Received stop signal. Stopping WireGuard Dashboard and Tor."
  echo "[WIREGATE] DEBUG: Signal received at $(date)"
  
  # Set a timeout for graceful shutdown (10 seconds)
  timeout=10
  start_time=$(date +%s)
  
  # Stop the main wiregate process
  echo "[WIREGATE] DEBUG: Starting wiregate.sh stop process"
  ./wiregate.sh stop &
  local stop_pid=$!
  echo "[WIREGATE] DEBUG: Stop process PID: $stop_pid"
  
  # Wait for graceful shutdown with timeout
  while kill -0 "$stop_pid" 2>/dev/null; do
    current_time=$(date +%s)
    elapsed=$((current_time - start_time))
    if [ $elapsed -ge $timeout ]; then
      echo "[WIREGATE] Graceful shutdown timeout reached after ${elapsed}s. Force killing processes..."
      kill -KILL "$stop_pid" 2>/dev/null || true
      break
    fi
    sleep 0.1
  done
  
  # Force kill any remaining processes immediately
  # Since we don't have ps/pgrep, we'll rely on the main stop process
  # to handle cleanup through the wiregate.sh script
  # Additional cleanup will be handled by the main process
  
  printf "[WIREGATE] All processes stopped.\n"
  printf "%s\n" "$equals"
  exit 0
}


# Fix permissions for non-root user (if running as wiregate user)
# This handles volume mounts that may have incorrect ownership
if [ "$(id -u)" != "0" ]; then
    # Running as non-root user, fix permissions using sudo
    printf "[WIREGATE] Fixing permissions for non-root user...\n"
    # Fix /WireGate directories
    sudo chown -R wiregate:wiregate /WireGate/db /WireGate/log /WireGate/SSL_CERT 2>/dev/null || true
    sudo chmod -R 755 /WireGate/db /WireGate/log /WireGate/SSL_CERT 2>/dev/null || true
    # Fix /WireGate/dnscrypt: ./configs/dnscrypt is bind-mounted from the host
    # so its ownership reflects the host filesystem rather than the Dockerfile
    # chown. Reclaim it for the wiregate user so the `sed -i` below (which has
    # to write a sibling temp file) does not fail with "Permission denied".
    sudo chown -R wiregate:wiregate /WireGate/dnscrypt 2>/dev/null || true
    sudo chmod -R u+rwX /WireGate/dnscrypt 2>/dev/null || true
    # Fix /etc/wireguard if mounted as volume
    # Fix directory permissions first
    sudo chown -R wiregate:wiregate /etc/wireguard 2>/dev/null || true
    sudo chmod -R 775 /etc/wireguard 2>/dev/null || true
    # Fix individual config files that might have been created by wg-quick with root ownership
    # wg-quick creates files with 600 permissions and root ownership, we need to fix those
    if [ -d /etc/wireguard ]; then
        for conf_file in /etc/wireguard/*.conf; do
            if [ -f "$conf_file" ]; then
                sudo chown wiregate:wiregate "$conf_file" 2>/dev/null || true
                sudo chmod 664 "$conf_file" 2>/dev/null || true
            fi
        done
    fi
    # Fix iptable-rules directory
    sudo chown -R wiregate:wiregate /WireGate/iptable-rules 2>/dev/null || true
    sudo chmod -R 755 /WireGate/iptable-rules 2>/dev/null || true
    # Fix Tor directories - explicitly create parent directories first
    sudo mkdir -p /var/lib/tor 2>/dev/null || true
    sudo mkdir -p /var/log/tor 2>/dev/null || true
    sudo mkdir -p /var/lib/tor/vanguards 2>/dev/null || true
    sudo mkdir -p /WireGate/tor /etc/tor 2>/dev/null || true
    sudo chown -R wiregate:wiregate /WireGate/tor 2>/dev/null || true
    sudo chmod 755 /WireGate/tor 2>/dev/null || true
    sudo chown -R tor:tor /var/lib/tor /var/log/tor 2>/dev/null || true
    sudo chmod 750 /var/lib/tor 2>/dev/null || true
    sudo chown -R tor:tor /var/lib/tor/vanguards 2>/dev/null || true
    sudo chmod 700 /var/lib/tor/vanguards 2>/dev/null || true
    sudo chmod 755 /var/log/tor /etc/tor 2>/dev/null || true
fi

# Toggle the dnscrypt-proxy upstream-via-Tor SOCKS proxy. Must run AFTER the
# permission-fix block above so the bind-mounted ./configs/dnscrypt directory
# is writable by the wiregate user.
if [[ "$WGD_TOR_DNSCRYPT" == "true" ]]; then
    secure_exec sed -i "s/^#\(proxy = 'socks5:\/\/wiregate:9053'\)/\1/" "$dnscrypt_conf"
else
    secure_exec sed -i "s/^\(proxy = 'socks5:\/\/wiregate:9053'\)/#\1/" "$dnscrypt_conf"
fi

if [ ! -d "log" ]
	  then 
		printf "[WIREGATE] Creating WireGate Logs folder\n"
		secure_exec mkdir "log"
	fi
    if [ ! -d "db" ] 
		then 
			secure_exec mkdir "db"
    fi
    if [ ! -d "SSL_CERT" ] 
		then 
			secure_exec mkdir "SSL_CERT"
    fi

#MAIN
################################




secure_exec chmod u+x wiregate.sh





./wiregate.sh install

./wiregate.sh start &

# Keep the script running to handle signals
while true; do
    sleep 1
done 






