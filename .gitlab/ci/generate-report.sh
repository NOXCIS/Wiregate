#!/bin/bash
# =============================================================================
# WireGate CI — consolidated report package generator (report:aggregate job).
# =============================================================================
#
# Runs after every full pipeline.  The report:aggregate job `needs:` all the
# test / benchmark / stress jobs and downloads their artifacts into this
# workspace; this wrapper assembles them into a single, self-contained
# `report/` directory and drives .gitlab/ci/gen_report.py to produce the
# human-readable index + JUnit XML.
#
# Robustness first: every collection step is guarded so a missing artifact
# from a failing/absent upstream job never fails the report itself.  The job
# is intended to run with `when: always`.
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

REPORT_DIR="${WG_REPORT_DIR:-report}"
RESULTS_DIR="${WG_TEST_RESULTS_DIR:-test-results}"
COVERAGE_SRC="${WG_COVERAGE_DIR:-scripts/tests/traffic_weir/coverage_reports}"
WEIR_BINARY="${WG_WEIR_BINARY:-scripts/tests/traffic_weir/traffic-weir}"

echo "=== WireGate report:aggregate ==="
echo "Root:     $ROOT_DIR"
echo "Results:  $RESULTS_DIR"
echo "Coverage: $COVERAGE_SRC"
echo "Output:   $REPORT_DIR"
echo ""

# Fresh output tree.
rm -rf "$REPORT_DIR" 2>/dev/null || true
mkdir -p "$REPORT_DIR/artifacts" "$REPORT_DIR/coverage"

# ── 1. Preserve the raw artifacts inside the package (self-contained) ────────
if [ -d "$RESULTS_DIR" ]; then
    cp -a "$RESULTS_DIR" "$REPORT_DIR/artifacts/test-results" 2>/dev/null || true
    echo "Collected test-results/ into report package."
else
    echo "No $RESULTS_DIR/ directory — upstream test artifacts missing (continuing)."
fi

# ── 2. Coverage (traffic-weir llvm-cov) ──────────────────────────────────────
COVERAGE_ARG=""
if [ -d "$COVERAGE_SRC" ]; then
    # HTML report lands under coverage/traffic-weir/, machine-readable at root.
    if [ -d "$COVERAGE_SRC/html" ]; then
        mkdir -p "$REPORT_DIR/coverage/traffic-weir"
        cp -a "$COVERAGE_SRC/html/." "$REPORT_DIR/coverage/traffic-weir/" 2>/dev/null || true
    fi
    for f in cobertura.xml lcov.info summary.txt; do
        [ -f "$COVERAGE_SRC/$f" ] && cp -a "$COVERAGE_SRC/$f" "$REPORT_DIR/coverage/$f" 2>/dev/null || true
    done
    COVERAGE_ARG="$COVERAGE_SRC"
    echo "Collected traffic-weir coverage."
else
    echo "No coverage_reports/ — coverage section will note absence (continuing)."
fi

# ── 3. traffic-weir build artifact (record presence only) ────────────────────
if [ -f "$WEIR_BINARY" ]; then
    {
        echo "traffic-weir binary present at: $WEIR_BINARY"
        ls -l "$WEIR_BINARY" 2>/dev/null || true
        file "$WEIR_BINARY" 2>/dev/null || true
    } > "$REPORT_DIR/artifacts/traffic-weir-build.txt" 2>/dev/null || true
fi

# ── 4. Generate the consolidated report ──────────────────────────────────────
if command -v python3 >/dev/null 2>&1; then
    python3 .gitlab/ci/gen_report.py \
        --results-dir "$RESULTS_DIR" \
        --coverage-dir "$COVERAGE_ARG" \
        --out "$REPORT_DIR" || {
            echo "WARNING: gen_report.py exited non-zero — writing a minimal fallback index." >&2
            {
                echo "# WireGate CI Report (fallback)"
                echo ""
                echo "The report generator failed; raw artifacts are under artifacts/."
                echo "Generated: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
            } > "$REPORT_DIR/SUMMARY.md"
            [ -f "$REPORT_DIR/index.html" ] || cp "$REPORT_DIR/SUMMARY.md" "$REPORT_DIR/index.html" 2>/dev/null || true
        }
else
    echo "python3 not available — writing a minimal text-only report." >&2
    {
        echo "# WireGate CI Report (no python3)"
        echo ""
        echo "python3 was unavailable on the runner; only raw artifacts were collected."
        echo "See artifacts/ for the per-suite JSON, logs, benchmark summaries and coverage."
    } > "$REPORT_DIR/SUMMARY.md"
    cp "$REPORT_DIR/SUMMARY.md" "$REPORT_DIR/index.html" 2>/dev/null || true
    # Emit an empty-but-valid JUnit so artifacts:reports:junit never errors.
    printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' \
        '<testsuites name="WireGate CI" tests="0" failures="0" skipped="0"></testsuites>' \
        > "$REPORT_DIR/junit.xml"
fi

# Guarantee the files GitLab's artifacts:reports point at always exist.
[ -f "$REPORT_DIR/junit.xml" ] || printf '%s\n' \
    '<?xml version="1.0" encoding="UTF-8"?>' \
    '<testsuites name="WireGate CI" tests="0" failures="0" skipped="0"></testsuites>' \
    > "$REPORT_DIR/junit.xml"

echo ""
echo "=== Report package contents ($REPORT_DIR/) ==="
find "$REPORT_DIR" -maxdepth 2 -type f 2>/dev/null | sort || true
echo "=== Done ==="
exit 0
