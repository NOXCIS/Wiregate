#!/bin/sh
# Wait for the docker:dind service and verify the daemon is reachable.
set -eu

echo "Waiting for Docker daemon at ${DOCKER_HOST:-unix:///var/run/docker.sock}..."
for i in $(seq 1 30); do
    if docker info >/dev/null 2>&1; then
        echo "Docker daemon ready."
        docker info | sed -n '1,12p'
        exit 0
    fi
    sleep 2
done

echo "ERROR: Docker daemon not reachable after 60s." >&2
exit 1
