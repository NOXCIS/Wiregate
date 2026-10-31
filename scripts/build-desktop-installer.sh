#!/usr/bin/env bash
# Build WireGate desktop installers for the host platform with the Dioxus CLI.
#
# Usage:
#   scripts/build-desktop-installer.sh [--types "macos,dmg"] [--debug]
#
# Defaults are the native formats for the current OS:
#   macOS  -> macos,dmg
#   Linux  -> deb,appimage
#   Windows-> msi,nsis
#
# Artifacts are written to Src/rust/dist/desktop.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CRATE_ROOT="$ROOT/Src/rust"
TYPES=""
PROFILE=(--release)

while [[ $# -gt 0 ]]; do
  case "$1" in
    --types)
      TYPES="${2:?--types requires a comma-separated list}"
      shift 2
      ;;
    --types=*)
      TYPES="${1#--types=}"
      shift
      ;;
    --debug)
      PROFILE=()
      shift
      ;;
    -h|--help)
      sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if ! command -v dx >/dev/null 2>&1; then
  echo "error: the Dioxus CLI (dx) is required; install it with 'cargo install dioxus-cli --version 0.7.10 --locked'" >&2
  exit 1
fi

if [[ -z "$TYPES" ]]; then
  case "$(uname -s)" in
    Darwin) TYPES="macos,dmg" ;;
    Linux) TYPES="deb,appimage" ;;
    MINGW*|MSYS*|CYGWIN*|Windows_NT) TYPES="msi,nsis" ;;
    *)
      echo "error: unsupported host $(uname -s); pass --types explicitly" >&2
      exit 1
      ;;
  esac
fi

IFS=',' read -r -a type_list <<<"$TYPES"
type_args=()
for t in "${type_list[@]}"; do
  t="${t//[[:space:]]/}"
  [[ -n "$t" ]] && type_args+=(--package-types "$t")
done

if [[ ${#type_args[@]} -eq 0 ]]; then
  echo "error: no installer types selected" >&2
  exit 1
fi

cd "$CRATE_ROOT"
# The desktop binary target is named WireGate so Dioxus CLI 0.7 derives the
# bundle product name (WireGate.app, WireGate_<version>_<arch>.dmg) from it.

rm -rf dist/desktop
mkdir -p dist/desktop

dx bundle \
  --platform desktop \
  --package wiregate-desktop \
  "${PROFILE[@]}" \
  "${type_args[@]}" \
  --out-dir dist/desktop

echo
echo "Desktop installers:"
find dist/desktop -maxdepth 2 -type f \( \
  -name '*.dmg' -o -name '*.deb' -o -name '*.rpm' -o \
  -name '*.AppImage' -o -name '*.msi' -o -name '*-setup.exe' \) \
  -exec ls -lh {} \;
