#!/usr/bin/env bash
# Build the Dioxus web client and publish it where wiregate-server looks for
# static assets (Src/static/app/dist), and optionally collect a copy under
# Src/rust/dist/web.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CRATE_ROOT="$ROOT/Src/rust"
OUT_DIR="${WIREGATE_WEB_DIST:-$ROOT/Src/static/app/dist}"
COLLECT_DIR="$CRATE_ROOT/dist/web"
# Respect a shared CI target dir (CARGO_TARGET_DIR); local builds use the default.
TARGET_DIR="${CARGO_TARGET_DIR:-$CRATE_ROOT/target}"

if ! command -v dx >/dev/null 2>&1; then
  echo "error: the Dioxus CLI (dx) is required; install it with 'cargo install dioxus-cli --version 0.7.10 --locked'" >&2
  exit 1
fi

cd "$CRATE_ROOT"
# Dioxus leaves content-hashed assets from previous builds in the output tree;
# remove them so the published bundle only contains the current build.
rm -rf "$TARGET_DIR/dx/wiregate-web/release/web/public"
dx build --platform web --package wiregate-web --release

BUILT="$TARGET_DIR/dx/wiregate-web/release/web/public"
if [[ ! -f "$BUILT/index.html" ]]; then
  echo "error: expected Dioxus web build at $BUILT" >&2
  exit 1
fi

mkdir -p "$OUT_DIR" "$COLLECT_DIR"
find "$OUT_DIR" -mindepth 1 -delete
cp -R "$BUILT/." "$OUT_DIR/"
find "$COLLECT_DIR" -mindepth 1 -delete
cp -R "$BUILT/." "$COLLECT_DIR/"
cp "$CRATE_ROOT/wiregate-desktop/assets/icon.png" "$OUT_DIR/favicon.png"
cp "$CRATE_ROOT/wiregate-desktop/assets/icon.png" "$COLLECT_DIR/favicon.png"

echo "Web client published to $OUT_DIR"
echo "Web client collected at $COLLECT_DIR"
