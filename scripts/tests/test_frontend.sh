#!/bin/bash
# Frontend unit test suite (Vitest) — standalone, no live stack needed.
#
# Wraps the Vue/Vite app under Src/static/app so `vitest run` results are
# reported through the same JSON/summary framework as the API suites.  Uses
# MSW + happy-dom, so it needs no network and no Docker stack.
#
# Toolchain: Node + a package manager (pnpm preferred, npm fallback).  When the
# toolchain is absent the suite is skipped rather than failed, matching the
# suite-skips-missing-tools pattern.  Dependencies are installed on demand when
# node_modules is missing; a failed install skips (does not fail) the suite.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "frontend"

APP_DIR="$SRC_DIR/static/app"

echo "=========================================="
echo "Frontend Unit Tests (Vitest)"
echo "=========================================="
echo ""

if ! command -v node >/dev/null 2>&1; then
    test_skip "Frontend unit tests (vitest)" "node not installed"
    finish_suite "Frontend Unit Tests"
    exit $?
fi

if [ ! -f "$APP_DIR/package.json" ]; then
    test_skip "Frontend unit tests (vitest)" "Src/static/app/package.json not found"
    finish_suite "Frontend Unit Tests"
    exit $?
fi

# Pick a package manager: prefer pnpm (the project's lockfile), fall back to npm.
if command -v pnpm >/dev/null 2>&1; then
    PM=pnpm; INSTALL=(pnpm install --frozen-lockfile); RUNTEST=(pnpm test)
elif command -v npm >/dev/null 2>&1; then
    PM=npm; INSTALL=(npm ci); RUNTEST=(npm test --silent)
else
    test_skip "Frontend unit tests (vitest)" "neither pnpm nor npm installed"
    finish_suite "Frontend Unit Tests"
    exit $?
fi
echo "[FRONTEND] using package manager: $PM"

# Install dependencies on demand (vitest + happy-dom + msw live in node_modules).
if [ ! -d "$APP_DIR/node_modules" ]; then
    echo "[FRONTEND] node_modules missing — installing dependencies..."
    if ! ( cd "$APP_DIR" && "${INSTALL[@]}" ) >>"$API_LOG" 2>&1; then
        test_skip "Frontend unit tests (vitest)" "dependency install failed; see test-results/logs/frontend.log"
        finish_suite "Frontend Unit Tests"
        exit $?
    fi
fi

# ── Run vitest (CI mode: `vitest run` via the package's `test` script) ───────
echo "[FRONTEND] ${PM} test (vitest run)..."
if ( cd "$APP_DIR" && CI=true "${RUNTEST[@]}" ) >>"$API_LOG" 2>&1; then
    fe_count=$(grep -Eo 'Tests[[:space:]]+[0-9]+ passed' "$API_LOG" 2>/dev/null \
        | grep -Eo '[0-9]+ passed' | tail -1)
    test_pass "Frontend unit tests (vitest)${fe_count:+ — ${fe_count}}"
else
    fe_fail=$(grep -Eo 'Tests[[:space:]]+[0-9]+ failed' "$API_LOG" 2>/dev/null \
        | grep -Eo '[0-9]+ failed' | tail -1)
    test_fail "Frontend unit tests (vitest)" \
        "vitest run failed${fe_fail:+ (${fe_fail})}; see test-results/logs/frontend.log"
fi

finish_suite "Frontend Unit Tests"
exit $?
