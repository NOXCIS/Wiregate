#!/bin/sh
# Remove leftover compose containers on shared shell runners (fixed container_name).
set -eu

if [ -z "${CI:-}" ]; then
    exit 0
fi

# Docker is required for cleanup; skip on SaaS runners.
command -v docker >/dev/null 2>&1 || { echo "Docker not available — skipping cleanup."; exit 0; }

echo "Cleaning stale WireGate CI containers..."

docker rm -f \
    wiregate \
    wiregate-test-client \
    wiregate-redis \
    wiregate-postgres \
    wiregate-test-ldap \
    wiregate-test-mailpit \
    wiregate-test-dashboard-proxy \
    2>/dev/null || true

docker compose -f docker-compose.yml -f docker-compose.test.yml -f docker-compose.ci.yml down -v --remove-orphans 2>/dev/null || \
docker compose -f docker-compose.yml -f docker-compose.test.yml down -v --remove-orphans 2>/dev/null || true

# Remove any prefixed duplicates from interrupted compose runs.
docker ps -aq --filter 'name=wiregate' 2>/dev/null | xargs -r docker rm -f 2>/dev/null || true

# Docker bind mounts create root-owned files under configs/; fix for the next git checkout.
if [ -d configs ]; then
    docker run --rm -v "$(pwd)/configs:/c" alpine chown -R "$(id -u):$(id -g)" /c 2>/dev/null || true
fi

echo "CI stack cleanup done."
