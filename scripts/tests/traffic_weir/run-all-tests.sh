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

tc_run_docker() {
    local image="${WG_RUST_TC_IMAGE:-rust:1-slim-trixie}"
    docker run --rm \
        --cap-add NET_ADMIN --cap-add SYS_MODULE \
        -v /lib/modules:/lib/modules:ro \
        -v "$rust_root":/src:ro \
        "$image" \
        sh -c 'set -e
            apt-get update -qq && apt-get install -y -qq --no-install-recommends iproute2 kmod >/dev/null 2>&1
            mkdir -p /work
            tar -C /src --exclude=./target --exclude=./.git -cf - . | tar -C /work -xf -
            cd /work
            cargo test -p traffic-weir --features linux-tc -- --test-threads=1'
}

# Portable unit tests (run everywhere). wiregate-desktop needs GTK/WebKitGTK
# headers on Linux; the desktop binary is built in package:desktop:linux with
# the GTK builder image, so it is excluded from this headless gate.
run "Unit tests (all crates)"      cargo test --workspace --exclude wiregate-desktop --quiet

# tc/IFB integration + security suites (Linux + CAP_NET_ADMIN only).
if [[ "${WG_RUST_TC:-1}" = "0" ]]; then
    echo "Skipping linux-tc tests: WG_RUST_TC=0"
elif [[ "$(uname -s)" != "Linux" ]]; then
    echo "Skipping linux-tc tests: not running on Linux"
elif [[ "$(id -u)" = "0" ]] && command -v tc >/dev/null 2>&1; then
    run "Integration + security (linux-tc, direct root)" \
        cargo test -p traffic-weir --features linux-tc --quiet -- --test-threads=1
elif command -v docker >/dev/null 2>&1; then
    echo "== Integration + security (linux-tc, docker NET_ADMIN) =="
    if tc_run_docker; then
        echo "PASS: Integration + security (linux-tc, docker NET_ADMIN)"
        PASSED+=("Integration + security (linux-tc, docker NET_ADMIN)")
    else
        echo "FAIL: Integration + security (linux-tc, docker NET_ADMIN)"
        FAILED+=("Integration + security (linux-tc, docker NET_ADMIN)")
    fi
    echo
else
    echo "Skipping linux-tc tests: needs root, docker, or WG_RUST_TC=0"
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
