#!/bin/bash
# Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
# Under MIT License

# Fail fast and loud: abort on errors, treat unset variables as errors, and
# propagate failures through pipelines. Best-effort commands are explicitly
# guarded with `|| true` and optional env reads use `${VAR:-default}`.
set -euo pipefail

# Defence-in-depth wrapper for unprivileged commands.  Privileged
# operations go through /WireGate/sbin/<helper>.sh via sudo; this
# wrapper only validates argv and writes audit log entries.  See
# /WireGate/audit_shell.sh and SECURITY.md.
secure_exec() {
    /WireGate/audit_shell.sh "$@"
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


# Fix permissions for non-root user (if running as wiregate user).
# Bulk filesystem fixups are delegated to scoped helpers under
# /WireGate/sbin/ which hardcode every path they touch; the per-config
# fixup is handled per-file by fix-config-perms.sh which validates the
# basename. See SECURITY.md for the trust model.
if [ "$EUID" != "0" ]; then
    printf "[WIREGATE] Fixing permissions for non-root user...\n"
    sudo /WireGate/sbin/fix-permissions.sh
    # Tor is secondary to the dashboard: a failed dir setup (e.g. unwritable
    # host bind mounts) must not abort startup under `set -e`.
    sudo /WireGate/sbin/init-tor-dirs.sh || true
    # wg-quick rewrites /etc/wireguard/*.conf as root:root mode 0600 on
    # `wg-quick save`. Reclaim each conf for the wiregate user.
    if [ -d /etc/wireguard ]; then
        for conf_file in /etc/wireguard/*.conf; do
            [ -f "$conf_file" ] || continue
            sudo /WireGate/sbin/fix-config-perms.sh "$(basename "$conf_file")" 2>/dev/null || true
        done
    fi
fi

if [ "${TESTING_MODE:-}" = "true" ]; then
    : > /WireGate/.testing_mode 2>/dev/null || true
fi

# Toggle the dnscrypt-proxy upstream-via-Tor SOCKS proxy. Must run AFTER the
# permission-fix block above so the bind-mounted ./configs/dnscrypt directory
# is writable by the wiregate user. Skipped silently if the config is absent
# (dnscrypt is optional) so a missing file never aborts startup under `set -e`.
if [ -f "$dnscrypt_conf" ]; then
    if [[ "${WGD_TOR_DNSCRYPT:-}" == "true" ]]; then
        secure_exec sed -i "s/^#\(proxy = 'socks5:\/\/wiregate:9053'\)/\1/" "$dnscrypt_conf"
    else
        secure_exec sed -i "s/^\(proxy = 'socks5:\/\/wiregate:9053'\)/#\1/" "$dnscrypt_conf"
    fi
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




# wiregate.sh is chmod'd +x at image build time (see Dockerfile.nonroot
# RUN chmod +x /WireGate/wiregate.sh), so we no longer need a runtime
# chmod call here.  Keeping this comment for context.

# wg-quick / awg-quick evaluate PostUp/PreDown relative to the caller's cwd.
# iptable-rules live under /WireGate; symlink beside configs in both
# ${WGD_CONF_PATH:-/etc/wireguard} and /etc/amnezia/amneziawg.
wg_conf_path="${WGD_CONF_PATH:-/etc/wireguard}"
awg_conf_path="/etc/amnezia/amneziawg"
if [ -d /WireGate/iptable-rules ]; then
    if [ ! -e "${wg_conf_path}/iptable-rules" ]; then
        ln -sfn /WireGate/iptable-rules "${wg_conf_path}/iptable-rules"
    fi
    mkdir -p "$awg_conf_path"
    if [ ! -e "${awg_conf_path}/iptable-rules" ]; then
        ln -sfn /WireGate/iptable-rules "${awg_conf_path}/iptable-rules"
    fi
fi

bash ./wiregate.sh install

bash ./wiregate.sh start &

# Keep the script running to handle signals
while true; do
    sleep 1
done 






