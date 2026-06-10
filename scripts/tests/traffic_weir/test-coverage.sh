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
    cargo llvm-cov --workspace --html --output-dir "$out_dir"
    cargo llvm-cov --workspace --summary-only
    echo
    echo "HTML report: $out_dir/html/index.html"
else
    echo "cargo-llvm-cov not installed; install with:"
    echo "    cargo install cargo-llvm-cov"
    echo "Falling back to plain cargo test."
    cargo test --workspace
fi
