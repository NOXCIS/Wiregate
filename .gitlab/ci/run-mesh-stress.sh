#!/bin/bash
# Bring up the compose stack with the mesh profile and run test_mesh_stress.sh.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export COMPOSE_PROFILES=mesh
export DASHBOARD_TYPE=simple
export WG_DASHBOARD_TYPE=simple
export WG_TEST_RESULTS_DIR="$ROOT_DIR/test-results/simple"
export WG_TEARDOWN=1
export TEST_INFRA=1

source scripts/test_helpers.sh
mkdir -p "$WG_TEST_RESULTS_DIR/logs"

compose_up
compose_wait_healthy "$(compose_health_wait_seconds simple)" || {
    compose logs --tail 80 wiregate wiregate-node-b >&2 || true
    exit 1
}

rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
authenticate || exit 1

bash scripts/tests/test_mesh_stress.sh
