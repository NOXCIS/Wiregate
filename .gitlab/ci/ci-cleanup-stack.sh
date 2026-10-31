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

# ── Disk hygiene ────────────────────────────────────────────────────────────
# The self-hosted host has a small (~38G) disk; orphaned volumes and build
# cache from prior runs accumulate and eventually exhaust it mid-build ("no
# space left on device").  Reclaim orphans now.  This runs BEFORE prepare-env,
# so the freshly-seeded ci_* volumes are safe.  Only volumes/cache not attached
# to a running container are removed.
avail_pct="$(df --output=pcent / 2>/dev/null | tr -dc '0-9' || echo 0)"
echo "Disk usage before prune: ${avail_pct}%"
docker volume prune -af >/dev/null 2>&1 || true
docker image prune -f >/dev/null 2>&1 || true
# Never wipe the BuildKit cache here. Every compose job rebuilds the
# production image, so the cached `cargo install dioxus-cli` and release
# Rust layers are what keep those rebuilds to seconds. A wholesale
# `builder prune -af` in before_script forced an ~8 minute cold build per
# job and churned the very disk it was supposed to save. Only trim when the
# volume is critically full, keeping the most recent layers.
if [ "${avail_pct:-0}" -ge 90 ]; then
    echo "Disk critically full — trimming build cache (keeping 4GB)."
    docker builder prune -af --keep-storage 4GB >/dev/null 2>&1 || \
        docker builder prune -af >/dev/null 2>&1 || true
fi
# If still tight (>85% used), drop unused images aggressively too.
avail_pct="$(df --output=pcent / 2>/dev/null | tr -dc '0-9' || echo 0)"
if [ "${avail_pct:-0}" -gt 85 ]; then
    echo "Disk still >85% — pruning unused images."
    docker image prune -af >/dev/null 2>&1 || true
fi
echo "Disk usage after prune: $(df --output=pcent / 2>/dev/null | tr -dc '0-9' || echo '?')%"

echo "CI stack cleanup done."
