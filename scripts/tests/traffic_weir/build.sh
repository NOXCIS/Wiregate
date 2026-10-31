#!/bin/bash
# Build script for traffic-weir (Rust).
#
# The Go implementation was removed after the parity harness went green.
# The production source now lives in Src/rust/traffic-weir/; this script is
# a thin wrapper that invokes cargo for the caller's convenience so that
# existing make/CI targets keep working.

set -euo pipefail

echo "Building traffic-weir (rust)..."

# Locate the workspace root relative to this script.
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
rust_root="$(cd "$here/../../../Src/rust" && pwd)"

(cd "$rust_root" && cargo build --release --bin traffic-weir)

out="${CARGO_TARGET_DIR:-$rust_root/target}/release/traffic-weir"

if [[ -x "$out" ]]; then
    cp -f "$out" "$here/traffic-weir"
    echo "Build successful: $here/traffic-weir"
    echo
    echo "Usage examples:"
    echo "  ./traffic-weir -interface wg0 -peer <peer-key> -upload-rate 1000 -download-rate 2000"
    echo "  ./traffic-weir -interface wg0 -peer <peer-key> -remove"
    echo "  ./traffic-weir -interface wg0 -nuke"
else
    echo "Build failed"
    exit 1
fi
