#!/bin/sh
# Wait for Docker; on shell executors use the host socket (job image/services are ignored).
set -eu

if ! docker info >/dev/null 2>&1; then
    if [ -S /var/run/docker.sock ]; then
        echo "Switching to host Docker socket (shell executor)."
        export DOCKER_HOST=unix:///var/run/docker.sock
        unset DOCKER_TLS_CERTDIR
    fi
fi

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
