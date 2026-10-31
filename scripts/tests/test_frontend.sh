#!/bin/bash
# Web client build suite (Dioxus/WASM) — standalone, no live stack or Node.
#
# 1. Compiles the shared UI tests (`cargo test -p wiregate-ui`).
# 2. Type-checks the browser entrypoint for wasm32.
# 3. When the Dioxus CLI is installed, performs the release WASM bundle and
#    verifies index.html + hashed assets. CI installs `dx`; developer hosts
#    without it still get the portable compile checks.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "frontend"

RUST_DIR="$SRC_DIR/rust"

echo "=========================================="
echo "Web Client Build (Dioxus 0.7 / WASM)"
echo "=========================================="
echo ""

if ! command -v cargo >/dev/null 2>&1; then
    test_skip "Dioxus web client (WASM)" "cargo not installed"
    finish_suite "Web Client Build"
    exit $?
fi

if [ ! -f "$RUST_DIR/Cargo.toml" ]; then
    test_skip "Dioxus web client (WASM)" "Src/rust/Cargo.toml not found"
    finish_suite "Web Client Build"
    exit $?
fi

# ── 1. Shared UI unit tests ──────────────────────────────────────────────────
echo "[WEB] cargo test -p wiregate-ui..."
if ( cd "$RUST_DIR" && cargo test -p wiregate-ui --quiet ) >>"$API_LOG" 2>&1; then
    test_pass "Shared Dioxus UI tests (wiregate-ui)"
else
    test_fail "Shared Dioxus UI tests (wiregate-ui)" \
        "cargo test -p wiregate-ui failed; see test-results/logs/frontend.log"
fi

# ── 2. Browser entrypoint wasm compile check ─────────────────────────────────
# `Src/rust/rust-toolchain.toml` pins the compiler version, so ask rustup from
# the crate root: a target installed for `stable` is invisible to the pinned
# toolchain and cargo would fail with "can't find crate for `core`".
if ! ( cd "$RUST_DIR" && rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown ); then
    echo "[WEB] installing wasm32-unknown-unknown for the pinned toolchain..."
    ( cd "$RUST_DIR" && rustup target add wasm32-unknown-unknown ) >>"$API_LOG" 2>&1 || true
fi

if ( cd "$RUST_DIR" && rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown ); then
    echo "[WEB] cargo check -p wiregate-web --target wasm32-unknown-unknown..."
    if ( cd "$RUST_DIR" && cargo check -p wiregate-web --target wasm32-unknown-unknown --quiet ) >>"$API_LOG" 2>&1; then
        test_pass "Browser entrypoint compiles for wasm32"
    else
        test_fail "Browser entrypoint compiles for wasm32" \
            "cargo check -p wiregate-web failed; see test-results/logs/frontend.log"
    fi
else
    test_skip "Browser entrypoint compiles for wasm32" \
        "wasm32-unknown-unknown target not installed"
fi

# ── 3. Release WASM bundle (requires dx) ─────────────────────────────────────
if command -v dx >/dev/null 2>&1; then
    echo "[WEB] dx build --platform web --package wiregate-web --release..."
    if ( cd "$RUST_DIR" && dx build --platform web --package wiregate-web --release ) >>"$API_LOG" 2>&1; then
        WEB_OUT="${CARGO_TARGET_DIR:-$RUST_DIR/target}/dx/wiregate-web/release/web/public"
        if [ -f "$WEB_OUT/index.html" ] && \
           find "$WEB_OUT/assets" -maxdepth 1 -type f -name '*.wasm' | grep -q .; then
            test_pass "Dioxus web release bundle (index.html + WASM assets)"
        else
            test_fail "Dioxus web release bundle" \
                "bundle missing index.html or WASM assets; see test-results/logs/frontend.log"
        fi
    else
        test_fail "Dioxus web release bundle" \
            "dx build failed; see test-results/logs/frontend.log"
    fi
else
    test_skip "Dioxus web release bundle" "dx (dioxus-cli 0.7.10) not installed"
fi

finish_suite "Web Client Build"
exit $?
