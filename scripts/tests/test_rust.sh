#!/bin/bash
# Rust workspace test suite (cargo test) — standalone, no live stack needed.
#
# Wraps the Rust workspace under Src/rust so `cargo test` results are reported
# through the same JSON/summary framework as the API suites.  Two logical
# checks are emitted:
#   1. Portable workspace tests   (cargo test --workspace, minus the
#      Linux-GTK desktop crate) — no special perms.
#   2. traffic-weir linux-tc tests (feature-gated, needs Linux + tc + root or
#      CAP_NET_ADMIN via Docker).  Skipped when WG_RUST_TC=0.
#
# Toolchain: cargo (Rust >= 1.85).  When cargo is absent the whole suite is
# skipped rather than failed, matching the suite-skips-missing-tools pattern.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "rust"

RUST_DIR="$SRC_DIR/rust"

echo "=========================================="
echo "Rust Workspace Tests (cargo test)"
echo "=========================================="
echo ""

# rust_test_counts LOGFILE — sum "test result: ok. N passed; M failed" lines
# into the globals RUST_PASSED / RUST_FAILED for a human-readable message.
rust_test_counts() {
    local logfile="$1"
    RUST_PASSED=$(grep -Eo '[0-9]+ passed' "$logfile" 2>/dev/null \
        | grep -Eo '[0-9]+' | awk '{s+=$1} END{print s+0}')
    RUST_FAILED=$(grep -Eo '[0-9]+ failed' "$logfile" 2>/dev/null \
        | grep -Eo '[0-9]+' | awk '{s+=$1} END{print s+0}')
}

if ! command -v cargo >/dev/null 2>&1; then
    test_skip "Rust workspace tests (portable)" "cargo not installed"
    test_skip "traffic-weir linux-tc tests" "cargo not installed"
    finish_suite "Rust Workspace"
    exit $?
fi

if [ ! -f "$RUST_DIR/Cargo.toml" ]; then
    test_skip "Rust workspace tests (portable)" "Src/rust/Cargo.toml not found"
    test_skip "traffic-weir linux-tc tests" "Src/rust workspace not found"
    finish_suite "Rust Workspace"
    exit $?
fi

# ── 1. Portable workspace tests ──────────────────────────────────────────────
# wiregate-desktop links GTK/WebKitGTK on Linux; those headers are only present
# in the desktop builder image (package:desktop:linux), so headless CI excludes
# that crate. Every other workspace member is still covered here.
echo "[RUST] cargo test --workspace --exclude wiregate-desktop (portable)..."
if ( cd "$RUST_DIR" && cargo test --workspace --exclude wiregate-desktop --quiet ) >>"$API_LOG" 2>&1; then
    rust_test_counts "$API_LOG"
    test_pass "Rust workspace tests (portable) — ${RUST_PASSED:-?} passed"
else
    rust_test_counts "$API_LOG"
    test_fail "Rust workspace tests (portable)" \
        "cargo test --workspace (excluding wiregate-desktop) failed (${RUST_PASSED:-?} passed, ${RUST_FAILED:-?} failed); see test-results/logs/rust.log"
fi

# ── 2. traffic-weir linux-tc tests (need CAP_NET_ADMIN) ──────────────────────
# These create dummy interfaces (`ip link add … type dummy`) and attach real
# qdiscs via `tc`, so they need Linux + iproute2 + CAP_NET_ADMIN.  Preference:
#   a) run directly when already privileged (root);
#   b) otherwise run in a throwaway `rust` container with --cap-add NET_ADMIN
#      (no host root needed) — the idiomatic way to get the capability on an
#      unprivileged dev host;
#   c) skip when WG_RUST_TC=0 or neither privilege nor Docker is available.

# Run the linux-tc tests directly on this host (assumes sufficient privilege).
tc_run_direct() {
    ( cd "$RUST_DIR" && cargo test -p traffic-weir --features linux-tc --quiet -- --test-threads=1 ) >>"$API_LOG" 2>&1
}

# Run the linux-tc tests inside a rust container with CAP_NET_ADMIN.  The
# workspace is mounted read-only at /src and copied (sans target/.git) into a
# writable container-local /work, so nothing on the host is mutated — including
# the `traffic-weir.log` the tests write to their cwd.  SYS_MODULE +
# /lib/modules let the kernel autoload the `dummy`/`sch_hfsc` modules the tests
# create interfaces and qdiscs against.
tc_run_docker() {
    local image="${WG_RUST_TC_IMAGE:-rust:1-slim-trixie}"
    docker run --rm \
        --cap-add NET_ADMIN --cap-add SYS_MODULE \
        -v /lib/modules:/lib/modules:ro \
        -v "$RUST_DIR":/src:ro \
        "$image" \
        sh -c 'set -e
            apt-get update -qq && apt-get install -y -qq --no-install-recommends iproute2 kmod >/dev/null 2>&1
            mkdir -p /work
            tar -C /src --exclude=./target --exclude=./.git -cf - . | tar -C /work -xf -
            cd /work
            cargo test -p traffic-weir --features linux-tc -- --test-threads=1' \
        >>"$API_LOG" 2>&1
}

if [ "${WG_RUST_TC:-1}" = "0" ]; then
    test_skip "traffic-weir linux-tc tests" "WG_RUST_TC=0"
elif [ "$(uname -s)" != "Linux" ]; then
    test_skip "traffic-weir linux-tc tests" "not Linux"
elif [ "$(id -u)" = "0" ] && command -v tc >/dev/null 2>&1; then
    echo "[RUST] cargo test -p traffic-weir --features linux-tc (direct, root)..."
    if tc_run_direct; then
        test_pass "traffic-weir linux-tc tests (direct)"
    else
        test_fail "traffic-weir linux-tc tests (direct)" "cargo test --features linux-tc failed; see test-results/logs/rust.log"
    fi
elif command -v docker >/dev/null 2>&1; then
    echo "[RUST] cargo test -p traffic-weir --features linux-tc (rust container, CAP_NET_ADMIN)..."
    if tc_run_docker; then
        test_pass "traffic-weir linux-tc tests (docker NET_ADMIN)"
    else
        test_fail "traffic-weir linux-tc tests (docker NET_ADMIN)" "linux-tc tests failed in container; see test-results/logs/rust.log"
    fi
else
    test_skip "traffic-weir linux-tc tests" "needs root, docker, or unset WG_RUST_TC=0 to skip"
fi

finish_suite "Rust Workspace"
exit $?
