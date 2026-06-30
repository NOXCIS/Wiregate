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

# Seed the CI named SSL volume (docker-compose.ci.yml) from host-generated certs.
# Skip when docker is unavailable (GitLab SaaS runners).
if [ -n "${CI:-}" ] && [ -f docker-compose.ci.yml ] && command -v docker >/dev/null 2>&1; then
    ssl_vol="$(basename "$(pwd)" | tr '[:upper:]' '[:lower:]')_ci_ssl"
    docker volume create "$ssl_vol" 2>/dev/null || true
    docker run --rm -v "${ssl_vol}:/ssl" -v "$(pwd)/configs/ssl:/src:ro" alpine \
        sh -c 'cp -a /src/. /ssl/'
fi

echo "CI env ready (.env + SSL under configs/ssl/)"
