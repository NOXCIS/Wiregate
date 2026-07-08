#!/bin/bash
# =============================================================================
# Reconfigure the docker-ci GitLab runner from the Docker executor to the
# shell executor.
#
# WHY: the WireGate compose stack uses host bind-mounts (configs/postgres/*,
# configs/redis/*, init.sql, SSL, etc.).  Under the Docker executor the job
# runs inside a docker:27-cli container and `docker compose` talks to the HOST
# daemon, but the compose files resolve bind-mount sources to the job
# container's workspace path (/builds/wiregate1/Wiregate/...), which does not
# exist on the host.  The host daemon then bind-mounts empty dirs in place of
# config files — postgres reads a garbage postgresql.conf and crash-loops,
# which is the "inconsistent test passes" symptom.
#
# The shell executor runs jobs directly on the host, so `docker compose` and
# its bind-mounts resolve against a real host checkout and Just Work.  The host
# already has git/bash/curl/python3/docker/compose/node/pnpm/cargo, and the
# gitlab-runner user is in the docker group.
#
# Run:  sudo bash fix-runner-executor.sh
# =============================================================================
set -euo pipefail

CONFIG=/etc/gitlab-runner/config.toml

if [ "$(id -u)" != "0" ]; then
    echo "ERROR: run as root (sudo bash $0)" >&2
    exit 1
fi
[ -f "$CONFIG" ] || { echo "ERROR: $CONFIG not found" >&2; exit 1; }

ts="$(date +%Y%m%d-%H%M%S)"
cp -a "$CONFIG" "${CONFIG}.bak-${ts}"
echo "Backed up $CONFIG -> ${CONFIG}.bak-${ts}"

if ! grep -q 'executor *= *"docker"' "$CONFIG"; then
    echo "No 'executor = \"docker\"' found — already shell, or different layout."
    grep -n 'executor' "$CONFIG" || true
else
    sed -i 's/executor *= *"docker"/executor = "shell"/' "$CONFIG"
    echo "Switched executor: docker -> shell"
fi

echo "--- current executor line(s) ---"
grep -n 'executor' "$CONFIG" || true

# Validate config before restarting.
if gitlab-runner verify >/dev/null 2>&1; then
    echo "Runner config verified."
fi

gitlab-runner restart
sleep 2
gitlab-runner status || true
echo "Done. The runner is now a shell executor."
