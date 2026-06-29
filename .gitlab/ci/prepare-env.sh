#!/bin/bash
# Prepare a CI-safe .env and config dirs for docker-compose test runs.
# Uses example.env.txt values aligned with configs/redis/redis.conf — no secrets
# beyond fixed test credentials suitable for ephemeral CI stacks.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

if [ -n "${CI:-}" ]; then
    sh .gitlab/ci/ci-cleanup-stack.sh
fi

mkdir -p configs/{ssl,logs,master-key,tor,tor-staging,dnscrypt}

if [ ! -f .env ]; then
    cp example.env.txt .env
    # Faster, deterministic test stack (matches docker-compose.test.yml overrides).
    sed -i 's/^WGD_TOR_PROXY=.*/WGD_TOR_PROXY=false/' .env
    sed -i 's/^DASHBOARD_TYPE=.*/DASHBOARD_TYPE=simple/' .env
    # example.env.txt sets WGD_REMOTE_ENDPOINT_PORT=80; Settings also uses it as app_port.
    sed -i 's/^WGD_REMOTE_ENDPOINT_PORT=.*/WGD_REMOTE_ENDPOINT_PORT=6060/' .env
fi

if [ ! -f configs/ssl/cert.pem ] || [ ! -f configs/ssl/key.pem ]; then
    bash scripts/generate-ssl-certs.sh
fi

echo "CI env ready (.env + SSL under configs/ssl/)"
