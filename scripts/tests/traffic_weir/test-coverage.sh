#!/bin/bash
# traffic-weir coverage (Rust port).
#
# The Go coverage harness was removed with the Go source. This wrapper runs
# cargo-llvm-cov against the Rust crate if installed; otherwise it falls
# back to `cargo test` without coverage so CI still gets a signal.

set -euo pipefail

echo "Generating traffic-weir coverage..."
echo "================================================="

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
rust_root="$(cd "$here/../../../Src/rust" && pwd)"
out_dir="$here/coverage_reports"
mkdir -p "$out_dir"

cd "$rust_root"

if cargo llvm-cov --version >/dev/null 2>&1; then
    # Gather coverage once (--no-report runs the tests + collects profile data),
    # then emit every report format from that single data set.  This keeps CI
    # fast (tests run once) and lets the report:aggregate job surface machine-
    # readable coverage in the GitLab UI.  Each `report` format is guarded so a
    # single unsupported flag never fails the coverage job.
    if cargo llvm-cov --workspace --no-report; then
        cargo llvm-cov report --html --output-dir "$out_dir" || true
        cargo llvm-cov report --summary-only | tee "$out_dir/summary.txt" || true
        cargo llvm-cov report --cobertura --output-path "$out_dir/cobertura.xml" || true
        cargo llvm-cov report --lcov --output-path "$out_dir/lcov.info" || true
    else
        # Fallback to the original single-shot HTML run if --no-report is
        # unavailable on this cargo-llvm-cov version.
        cargo llvm-cov --workspace --html --output-dir "$out_dir"
        cargo llvm-cov --workspace --summary-only | tee "$out_dir/summary.txt" || true
    fi
    echo
    echo "HTML report: $out_dir/html/index.html"
else
    echo "cargo-llvm-cov not installed; install with:"
    echo "    cargo install cargo-llvm-cov"
    echo "Falling back to plain cargo test."
    cargo test --workspace
fi
