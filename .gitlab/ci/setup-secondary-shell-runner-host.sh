#!/bin/bash
# Provision a Debian shell executor host (e.g. docker-ci-01) to match docker-ci.
#
# GitLab Runner shell jobs invoke `su -s /bin/bash gitlab-runner -c 'bash -l …'`.
# The service must run as root with `--user gitlab-runner` (see docker-ci systemd unit).
# Running the service directly as gitlab-runner makes `su` prompt for a password and
# every job dies in "prepare environment" with the shell-profile-loading message.
#
# Run on the runner host:  sudo bash setup-secondary-shell-runner-host.sh
set -euo pipefail

if [ "$(id -u)" != 0 ]; then
  echo "ERROR: run as root (sudo bash $0)" >&2
  exit 1
fi

UNIT=/etc/systemd/system/gitlab-runner.service
RUNNER_BIN=/usr/local/bin/gitlab-runner
[ -x "$RUNNER_BIN" ] || RUNNER_BIN=/usr/bin/gitlab-runner

if [ -f "$UNIT" ]; then
  ts="$(date +%Y%m%d-%H%M%S)"
  cp -a "$UNIT" "${UNIT}.bak-${ts}"
  cat >"$UNIT" <<UNITEOF
[Unit]
Description=GitLab Runner
ConditionFileIsExecutable=${RUNNER_BIN}
After=network.target

[Service]
StartLimitInterval=5
StartLimitBurst=10
ExecStart=${RUNNER_BIN} run --config /etc/gitlab-runner/config.toml --working-directory /home/gitlab-runner --service gitlab-runner --user gitlab-runner
Restart=always
RestartSec=30
EnvironmentFile=-/etc/sysconfig/gitlab-runner

[Install]
WantedBy=multi-user.target
UNITEOF
  systemctl daemon-reload
  systemctl restart gitlab-runner
fi

# Runner prefers /usr/local/bin/bash; a broken wrapper breaks all jobs (bash.bin missing).
if [ ! -e /usr/local/bin/bash ] || [ ! -x /usr/local/bin/bash ]; then
  ln -sf /usr/bin/bash /usr/local/bin/bash
fi

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
  build-essential rustc cargo nodejs npm git curl ca-certificates

if ! command -v pnpm >/dev/null 2>&1; then
  npm install -g pnpm@10
fi

usermod -aG docker gitlab-runner 2>/dev/null || true

# Shared Rust toolchain home used by CI (.gitlab/ci/rust-env.sh). Lives outside
# the runner builds volume so nightly pipelines cannot fill the disk by
# re-downloading toolchains into project dirs.
if id gitlab-runner >/dev/null 2>&1; then
  install -d -o gitlab-runner -g gitlab-runner \
    /opt/wg-ci/rust /opt/wg-ci/rust/cargo /opt/wg-ci/rust/rustup
else
  echo "WARN: gitlab-runner user missing — create /opt/wg-ci/rust/{cargo,rustup} manually." >&2
fi

echo "gitlab-runner status:"
gitlab-runner status || true
echo "Toolchain:"
command -v cc rustc cargo node pnpm docker
