#!/bin/bash
# Static checks: bash syntax across repository shell entrypoints and helpers.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

echo "=== bash -n on all shell scripts ==="
fail=0
while IFS= read -r -d '' script; do
    if ! bash -n "$script"; then
        echo "FAIL: $script" >&2
        fail=1
    fi
done < <(find scripts .gitlab Src -name '*.sh' -not -path '*/venv/*' -print0)
[ "$fail" -eq 0 ] || exit 1

echo "=== Rust manifest check ==="
if command -v cargo >/dev/null 2>&1; then
    ( cd Src/rust && cargo metadata --no-deps --format-version 1 >/dev/null )
else
    echo "cargo not on PATH; skipping metadata check (Rust jobs cover it)."
fi

echo "Lint checks passed."
