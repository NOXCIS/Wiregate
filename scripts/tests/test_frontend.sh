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

# Where to drop the machine-readable artifacts (JUnit + cobertura/lcov) so the
# CI job (artifacts:reports) and report:aggregate pick coverage up.
FE_JUNIT="$WG_TEST_RESULTS_DIR/frontend-junit.xml"
FE_COV_DIR="$APP_DIR/coverage"
mkdir -p "$WG_TEST_RESULTS_DIR"

# vitest args: run once, with coverage (enforces the floor in vitest.config.js)
# plus a JUnit reporter alongside the default console reporter.
VITEST_ARGS=(run --coverage --reporter=default --reporter=junit --outputFile="$FE_JUNIT")

# Pick a package manager: prefer pnpm (the project's lockfile), fall back to npm.
if command -v pnpm >/dev/null 2>&1; then
    PM=pnpm; INSTALL=(pnpm install --frozen-lockfile); RUNTEST=(pnpm exec vitest "${VITEST_ARGS[@]}")
elif command -v npm >/dev/null 2>&1; then
    PM=npm; INSTALL=(npm ci); RUNTEST=(npx --no-install vitest "${VITEST_ARGS[@]}")
else
    test_skip "Frontend unit tests (vitest)" "neither pnpm nor npm installed"
    finish_suite "Frontend Unit Tests"
    exit $?
fi
echo "[FRONTEND] using package manager: $PM"

# Install/sync dependencies (vitest + happy-dom + msw + @vitest/coverage-v8 live
# in node_modules).  We ALWAYS run the install — not just when node_modules is
# absent — because CI caches node_modules across pipelines (cache key
# frontend-<ref>), so a node_modules restored from before a new devDependency
# was added (e.g. @vitest/coverage-v8) would otherwise never pick it up and
# `vitest run --coverage` fails with "Cannot find dependency '@vitest/coverage-v8'".
# --frozen-lockfile / npm ci keep it deterministic and are a fast no-op when the
# tree already matches the lockfile; they still link any packages missing from a
# stale node_modules.
echo "[FRONTEND] syncing dependencies with lockfile (${PM})..."
if ! ( cd "$APP_DIR" && "${INSTALL[@]}" ) >>"$API_LOG" 2>&1; then
    test_skip "Frontend unit tests (vitest)" "dependency install failed; see test-results/logs/frontend.log"
    finish_suite "Frontend Unit Tests"
    exit $?
fi

# ── Run vitest with coverage (CI mode) ───────────────────────────────────────
# A non-zero exit means either a failing test OR a coverage threshold breach
# (vitest.config.js enforces a floor) — both are real failures.
echo "[FRONTEND] ${PM} vitest run --coverage..."
if ( cd "$APP_DIR" && CI=true "${RUNTEST[@]}" ) >>"$API_LOG" 2>&1; then
    fe_count=$(grep -Eo 'Tests[[:space:]]+[0-9]+ passed' "$API_LOG" 2>/dev/null \
        | grep -Eo '[0-9]+ passed' | tail -1)
    test_pass "Frontend unit tests (vitest)${fe_count:+ — ${fe_count}}"
else
    fe_fail=$(grep -Eo 'Tests[[:space:]]+[0-9]+ failed' "$API_LOG" 2>/dev/null \
        | grep -Eo '[0-9]+ failed' | tail -1)
    # Distinguish a coverage-threshold breach from a test failure for triage.
    if grep -qiE 'coverage.*(threshold|does not meet)' "$API_LOG" 2>/dev/null; then
        test_fail "Frontend unit tests (vitest)" \
            "coverage below configured threshold${fe_fail:+; also ${fe_fail}}; see test-results/logs/frontend.log"
    else
        test_fail "Frontend unit tests (vitest)" \
            "vitest run failed${fe_fail:+ (${fe_fail})}; see test-results/logs/frontend.log"
    fi
fi

# Surface the coverage summary on stdout so the CI job's `coverage:` regex can
# scrape it (vitest's own output went to the suite log above, not the trace).
grep -E '^(Statements|Branches|Functions|Lines)[[:space:]]*:' "$API_LOG" 2>/dev/null || true

# ── Publish coverage artifacts for the CI job / report aggregator ────────────
if [ -f "$FE_COV_DIR/cobertura-coverage.xml" ]; then
    cp "$FE_COV_DIR/cobertura-coverage.xml" "$WG_TEST_RESULTS_DIR/frontend-coverage.xml" 2>/dev/null || true
fi
if [ -f "$FE_COV_DIR/lcov.info" ]; then
    cp "$FE_COV_DIR/lcov.info" "$WG_TEST_RESULTS_DIR/frontend-lcov.info" 2>/dev/null || true
fi

finish_suite "Frontend Unit Tests"
exit $?
