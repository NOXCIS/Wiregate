#!/bin/bash
# Static checks: bash syntax on scripts, Python compile on wiregate modules.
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
done < <(find scripts .gitlab -name '*.sh' -print0)
[ "$fail" -eq 0 ] || exit 1

echo "=== python3 -m py_compile on Src/wiregate ==="
while IFS= read -r -d '' py; do
    python3 -m py_compile "$py"
done < <(find Src/wiregate -name '*.py' -print0)

echo "Lint checks passed."
