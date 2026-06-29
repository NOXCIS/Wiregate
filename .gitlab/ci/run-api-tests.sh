#!/bin/bash
# Run API integration suites for one dashboard mode via run_all_tests.sh.
# Unit suites are expected to run in separate CI jobs (WG_SKIP_UNIT=1).
set -euo pipefail

MODE="${1:?usage: run-api-tests.sh simple|scale}"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export WG_DASHBOARD_MODES="$MODE"
export WG_SKIP_UNIT=1
export WG_RUN_STRESS=0
export WG_RUN_MESH_STRESS=0
export WG_TEARDOWN=1
export TEST_INFRA=1

echo "Running API suites (mode=${MODE})..."
bash scripts/tests/run_all_tests.sh
