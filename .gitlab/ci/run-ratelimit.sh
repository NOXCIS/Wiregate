#!/bin/bash
# =============================================================================
# CI runner for the dedicated brute-force / 429 rate-limit suite.
# =============================================================================
#
# Brings up an ISOLATED stack with TESTING_MODE=false (docker-compose.ratelimit.yml
# overlay) in scale mode (PostgreSQL + Redis, so /api/rate-limit-status is
# Redis-backed), then runs scripts/tests/test_ratelimit_bruteforce.sh which
# drives requests at the wiregate container's internal compose IP from the host
# (a non-loopback source) so the middleware actually enforces 429s.
#
# This stack is separate from the main test-api:core stack precisely because
# flipping TESTING_MODE off globally would trip throttling in every other suite.
# =============================================================================
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh || { echo "FAILED: prepare-env.sh" >&2; exit 1; }

# Real rate limiting (TESTING_MODE=false) via the extra overlay, scale mode for
# the Redis-backed rate-limit-status endpoint.
export WG_COMPOSE_EXTRA_FILE="docker-compose.ratelimit.yml"
export DASHBOARD_TYPE=scale
export WG_DASHBOARD_TYPE=scale
export WG_TEST_RESULTS_DIR="${WG_TEST_RESULTS_DIR:-$ROOT_DIR/test-results/ratelimit}"
export CI="${CI:-1}"

mkdir -p "$WG_TEST_RESULTS_DIR/logs"

# shellcheck source=../../scripts/test_helpers.sh
source scripts/test_helpers.sh || { echo "FAILED: source test_helpers.sh" >&2; exit 1; }

cleanup() { compose_down; }
trap cleanup EXIT

# Only the services the suite needs: scale backends + dashboard + proxy.  The
# suite sources its non-loopback requests from the host over the compose bridge
# (the wiregate container's internal 10.2.0.0/24 IP), so no client sidecar is
# required here.
compose_up redis postgres wiregate dashboard-proxy
if ! compose_wait_healthy "$(compose_health_wait_seconds scale)"; then
    compose logs --tail 60 wiregate >&2 || true
    echo "FAILED: wiregate never became healthy (ratelimit stack)" >&2
    exit 1
fi

rc=0
bash scripts/tests/test_ratelimit_bruteforce.sh || rc=$?

echo ""
if [ "$rc" -eq 0 ]; then
    echo "Rate-limit suite passed."
else
    echo "Rate-limit suite FAILED (rc=$rc)."
fi
exit "$rc"
