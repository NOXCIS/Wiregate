#!/bin/bash
# Bring up the compose stack with the mesh profile and run test_mesh_stress.sh
# in BOTH dashboard modes (simple = SQLite, scale = PostgreSQL + Redis).
#
# Mesh sync/connection state is persisted through the dashboard's backing store,
# so scale mode exercises a different code path (Postgres + Redis) than simple.
# Mesh stress is lightweight (~2–5 min at 20 nodes) so running both modes is
# cheap.  Mode switching follows the run-all-api.sh pattern: the first mode does
# a full compose_up, subsequent modes recreate only the wiregate container.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export COMPOSE_PROFILES=mesh
export TEST_INFRA=1
# Tear the whole stack down once, after the last mode.
export WG_TEARDOWN=0

source scripts/test_helpers.sh

# Guarantee teardown even when a mode fails hard under set -e — leftover
# stacks hold fixed host ports and poison the next job on this slot.
cleanup() { compose_down; }
trap cleanup EXIT

# Space-separated modes; override with WG_DASHBOARD_MODES to run a single mode.
read -r -a MESH_MODES <<< "${WG_DASHBOARD_MODES:-simple scale}"

FAILED=0
mode_idx=0
for mode in "${MESH_MODES[@]}"; do
    case "$mode" in
        simple|scale) ;;
        *) echo "Unknown dashboard mode '$mode' (expected simple or scale)" >&2; FAILED=$((FAILED + 1)); continue ;;
    esac

    echo ""
    echo "########## mesh stress — DASHBOARD_TYPE=${mode} ##########"

    export DASHBOARD_TYPE="$mode"
    export WG_DASHBOARD_TYPE="$mode"
    export WG_TEST_RESULTS_DIR="$ROOT_DIR/test-results/$mode"
    mkdir -p "$WG_TEST_RESULTS_DIR/logs"

    if [ "$mode_idx" -eq 0 ]; then
        compose_up
    else
        compose_recreate_wiregate
    fi

    if ! compose_wait_healthy "$(compose_health_wait_seconds "$mode")"; then
        compose logs --tail 80 wiregate wiregate-node-b >&2 || true
        echo "FAILED: mesh stress health check (${mode})" >&2
        FAILED=$((FAILED + 1))
        mode_idx=$((mode_idx + 1))
        continue
    fi
    # Mesh node-b may lag behind the primary; wait briefly but don't abort.
    compose_wait_service_healthy "$WG_NODE_B_CONTAINER" 180 || \
        echo -e "${YELLOW}node-b not healthy — mesh cross-node tests may skip/fail.${NC}" >&2

    rm -f "$COOKIE_FILE" "$CSRF_TOKEN_FILE"
    if ! authenticate; then
        echo "FAILED: authentication (${mode})" >&2
        FAILED=$((FAILED + 1))
        mode_idx=$((mode_idx + 1))
        continue
    fi

    # Stack is managed here; tell the suite not to touch lifecycle.
    NO_LIFECYCLE=1 bash scripts/tests/test_mesh_stress.sh || {
        echo "FAILED: mesh stress suite (${mode})" >&2
        FAILED=$((FAILED + 1))
    }

    mode_idx=$((mode_idx + 1))
done

compose_down

echo ""
if [ "$FAILED" -gt 0 ]; then
    echo "${FAILED} mesh stress mode(s) failed"
else
    echo "All mesh stress modes passed"
fi
exit "$FAILED"
