#!/bin/sh
# Wait for Docker. Shell executors use the host socket; docker executor uses DinD.
# On SaaS runners without Docker, this is a no-op.
set -eu

# Skip when docker is completely unavailable (GitLab SaaS runners).
command -v docker >/dev/null 2>&1 || { echo "Docker not available — skipping compose setup."; exit 0; }

if [ "${WG_CI_EXECUTOR:-shell}" = "shell" ] || [ -S /var/run/docker.sock ]; then
    echo "Shell executor: using host Docker socket."
    export DOCKER_HOST=unix:///var/run/docker.sock
    unset DOCKER_TLS_CERTDIR

    if docker info >/dev/null 2>&1; then
        echo "Host Docker daemon ready."
        docker info | sed -n '1,12p'
        exit 0
    fi

    echo "ERROR: host Docker not reachable (is docker running? is gitlab-runner in docker group?)" >&2
    exit 1
fi

echo "Waiting for Docker daemon at ${DOCKER_HOST:-tcp://docker:2376}..."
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
