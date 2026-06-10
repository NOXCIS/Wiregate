#!/bin/bash
# Comprehensive traffic-weir test suite (Rust port).
#
# The Go tests under tests/ were removed after the Rust rewrite; the full
# equivalent set now lives under Src/rust/traffic-weir/ as cargo unit and
# integration tests. This wrapper runs them with the tc-dependent subset
# gated behind the `linux-tc` feature so it stays portable.

set -o pipefail

echo "Running traffic-weir test suite..."
echo "=================================================="
echo

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
rust_root="$(cd "$here/../../../Src/rust" && pwd)"

FAILED=()
PASSED=()

run() {
    local name="$1"; shift
    echo "== $name =="
    if ( cd "$rust_root" && "$@" ); then
        echo "PASS: $name"
        PASSED+=("$name")
    else
        echo "FAIL: $name"
        FAILED+=("$name")
    fi
    echo
}

# Portable unit tests (run everywhere).
run "Unit tests (all crates)"      cargo test --workspace --quiet
# tc/IFB integration + security suites (Linux + root + tc only).
if [[ "$(uname -s)" == "Linux" ]]; then
    run "Integration + security (linux-tc)" \
        cargo test -p traffic-weir --features linux-tc --quiet
else
    echo "Skipping linux-tc tests: not running on Linux"
fi

echo "=================================================="
echo
echo "Summary:"
for s in "${PASSED[@]:-}"; do [[ -n "$s" ]] && echo "  PASS  $s"; done
for s in "${FAILED[@]:-}"; do [[ -n "$s" ]] && echo "  FAIL  $s"; done
echo
if [[ ${#FAILED[@]} -eq 0 ]]; then
    echo "All ${#PASSED[@]} suites passed."
    exit 0
else
    echo "${#FAILED[@]} suite(s) failed out of $(( ${#PASSED[@]} + ${#FAILED[@]} ))."
    exit 1
fi
