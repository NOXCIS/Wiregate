#!/bin/bash
# =============================================================================
# Python static-analysis gate (ruff) — REQUIRED, scoped to a safe rule subset.
# =============================================================================
#
# Runs ruff against Src/wiregate with a deliberately small, high-signal rule
# subset that the codebase already passes clean (verified), so this is a REAL
# blocking gate with no pre-existing backlog:
#
#   E9   syntax errors
#   F63  invalid comparisons / assertions on tuples
#   F7   misplaced statements (break/continue/return outside loops/funcs, etc.)
#   F82  undefined names  (catches e.g. a missing `from typing import Set`)
#
# Broader rules (F401 unused imports, style, etc.) have a large existing backlog
# and are intentionally NOT enabled here — widen WG_RUFF_SELECT over time as the
# backlog is cleared.
#
# ruff is resolved from PATH if present, otherwise via a pinned python:3.13-slim
# container (the self-hosted runner has docker but no pip).
# =============================================================================
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

RUFF_VERSION="${WG_RUFF_VERSION:-0.8.4}"
RUFF_SELECT="${WG_RUFF_SELECT:-E9,F63,F7,F82}"
RUFF_TARGET="${WG_RUFF_TARGET:-Src/wiregate}"
PY_IMAGE="${WG_PYTEST_IMAGE:-python:3.13-slim}"

echo "=== ruff static gate (select: ${RUFF_SELECT}) on ${RUFF_TARGET} ==="

if command -v ruff >/dev/null 2>&1; then
    echo "Using host ruff: $(ruff --version)"
    ruff check --select "$RUFF_SELECT" "$RUFF_TARGET"
elif command -v docker >/dev/null 2>&1; then
    echo "Host ruff absent — running ruff==${RUFF_VERSION} in ${PY_IMAGE} container"
    docker run --rm -v "$ROOT_DIR:/w" -w /w \
        -e PIP_DISABLE_PIP_VERSION_CHECK=1 \
        "$PY_IMAGE" \
        sh -c "pip install --no-cache-dir -q ruff==${RUFF_VERSION} && ruff check --select ${RUFF_SELECT} ${RUFF_TARGET}"
else
    echo "ERROR: neither ruff nor docker available on this runner." >&2
    exit 1
fi
