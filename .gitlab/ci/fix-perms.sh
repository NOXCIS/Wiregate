#!/bin/sh
# Reclaim root/container-owned paths under a WireGate checkout (shell runner).
# On SaaS runners without docker this is a no-op — root-owned files only happen
# when containers write to host bind-mounts via the Docker socket.
set -eu

# Skip entirely when docker is unavailable (GitLab SaaS runners).
command -v docker >/dev/null 2>&1 || exit 0

fix_tree() {
  [ -d "$1" ] || return 0
  echo "Fixing ownership: $1"
  docker run --rm -v "$1:/w" alpine sh -c \
    'rm -rf /w/configs/logs /w/configs/ssl /w/configs/master-key /w/configs/dnscrypt /w/configs/tor-staging 2>/dev/null; chown -R '"$(id -u):$(id -g)"' /w'
}

scope="${1:-workspace}"
fix_tree "${CI_PROJECT_DIR:-}"

if [ "$scope" = "all" ]; then
  for d in "${CI_BUILDS_DIR:-/home/gitlab-runner/builds}"/*/*/"${CI_PROJECT_PATH:-}"; do
    fix_tree "$d"
  done
fi
