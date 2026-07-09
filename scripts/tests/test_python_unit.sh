#!/bin/bash
# =============================================================================
# WireGate Python unit suite (pytest) — pure-logic, no live stack.
# =============================================================================
#
# Runs the pytest suite under Src/wiregate/tests against a curated set of pure
# functions (validators, SQL-identifier guards, IP/DNS parsing, serialisation).
# Emits, under $WG_TEST_RESULTS_DIR (default test-results/):
#
#   python-junit.xml       JUnit XML   (GitLab artifacts:reports:junit)
#   python-coverage.xml    Cobertura   (GitLab artifacts:reports:coverage_report)
#   api-tests-python.json  harness suite JSON (report:aggregate picks it up)
#
# Toolchain resolution:
#   • If `pytest` is already on PATH, run it directly (fast local path).
#   • Otherwise run pytest inside a pinned python:3.13-slim container.  The
#     self-hosted shell runner has docker but neither pip nor pytest, so this
#     keeps the job self-contained without mutating the host.  Container output
#     is chowned back to the invoking uid:gid so the runner's next `git
#     checkout` never trips over root-owned files.
# =============================================================================
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$ROOT_DIR"

RESULTS_DIR="${WG_TEST_RESULTS_DIR:-$ROOT_DIR/test-results}"
mkdir -p "$RESULTS_DIR"

# Results dir relative to the repo root (used inside the container mount).
case "$RESULTS_DIR" in
    "$ROOT_DIR"/*) REL_RESULTS="${RESULTS_DIR#"$ROOT_DIR"/}" ;;
    "$ROOT_DIR")   REL_RESULTS="test-results" ;;
    *)             REL_RESULTS="test-results" ;;   # arbitrary abs path → default under repo
esac

TESTS_DIR="Src/wiregate/tests"
PY_IMAGE="${WG_PYTEST_IMAGE:-python:3.13-slim}"
REQ_FILE="$TESTS_DIR/requirements-dev.txt"

# The pytest invocation, shared by the host and container paths.  Kept as a
# single string so it is identical in both.  COVERAGE_FILE is redirected under
# the results dir so no root-owned .coverage lands in the repo root.
pytest_cmd() {
    local rel="$1"
    cat <<CMD
COVERAGE_FILE="${rel}/.coverage" pytest \
    -c "${TESTS_DIR}/pytest.ini" "${TESTS_DIR}" \
    -p no:cacheprovider \
    --junitxml="${rel}/python-junit.xml" \
    --cov --cov-config="${TESTS_DIR}/.coveragerc" \
    --cov-report=xml:"${rel}/python-coverage.xml" \
    --cov-report=term
CMD
}

echo "=========================================="
echo "WireGate Python Unit Tests (pytest)"
echo "=========================================="
echo "Results: ${RESULTS_DIR}"
echo ""

rc=0
if command -v pytest >/dev/null 2>&1; then
    echo "[python-unit] using host pytest: $(command -v pytest)"
    export PYTHONDONTWRITEBYTECODE=1
    # shellcheck disable=SC2091
    eval "$(pytest_cmd "$REL_RESULTS")"
    rc=$?
elif command -v docker >/dev/null 2>&1; then
    echo "[python-unit] host pytest absent — running in ${PY_IMAGE} container"
    uid="$(id -u)"; gid="$(id -g)"
    docker run --rm \
        -v "$ROOT_DIR:/w" -w /w \
        -e PYTHONDONTWRITEBYTECODE=1 \
        -e PIP_DISABLE_PIP_VERSION_CHECK=1 \
        "$PY_IMAGE" \
        sh -c "pip install --no-cache-dir -q -r '${REQ_FILE}' && $(pytest_cmd "$REL_RESULTS"); rc=\$?; chown -R ${uid}:${gid} '${REL_RESULTS}' '${TESTS_DIR}' 2>/dev/null || true; exit \$rc"
    rc=$?
else
    echo "[python-unit] ERROR: neither pytest nor docker available on this runner." >&2
    rc=1
fi

# ── Convert JUnit → harness suite JSON so report:aggregate includes us ───────
JUNIT="$RESULTS_DIR/python-junit.xml"
SUITE_JSON="$RESULTS_DIR/api-tests-python.json"
if command -v python3 >/dev/null 2>&1 && [ -f "$JUNIT" ]; then
    python3 .gitlab/ci/junit_to_suite.py "$JUNIT" "$SUITE_JSON" "Python Unit (pytest)" || true
else
    echo "[python-unit] WARNING: could not produce ${SUITE_JSON} (python3 or junit missing)." >&2
fi

echo ""
if [ "$rc" -eq 0 ]; then
    echo "Python unit suite: PASS"
else
    echo "Python unit suite: FAIL (rc=$rc)"
fi
exit "$rc"
