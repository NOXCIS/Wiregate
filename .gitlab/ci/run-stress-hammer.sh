#!/bin/bash
# Full API hammer (test_stress.sh) — manual/scheduled only; multi-hour on large tunables.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

bash .gitlab/ci/prepare-env.sh

export WG_DASHBOARD_MODES=simple
export WG_SKIP_UNIT=1
export WG_RUN_STRESS=1
export WG_RUN_MESH_STRESS=0
export WG_TEARDOWN=1
export TEST_INFRA=1

bash scripts/tests/run_all_tests.sh
