#!/bin/sh
# Install CI dependencies on Alpine (docker executor) or Debian/Ubuntu (shell executor).
# On shell runners without root, skip install when commands are already on PATH.
set -eu

PKGS="${CI_DEPS:-bash curl openssl python3}"

missing=""
for cmd in $PKGS; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        missing="$missing $cmd"
    fi
done

if [ -z "$missing" ]; then
    echo "CI deps already present: $PKGS"
    exit 0
fi

echo "Missing CI deps:$missing"

if command -v apk >/dev/null 2>&1; then
    # shellcheck disable=SC2086
    apk add --no-cache $PKGS
elif command -v apt-get >/dev/null 2>&1 && [ "$(id -u)" = 0 ]; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # shellcheck disable=SC2086
    apt-get install -y -qq --no-install-recommends $PKGS
else
    echo "ERROR: missing commands:$missing — install on runner host or use a docker executor." >&2
    exit 1
fi

# Re-check after install attempt.
for cmd in $PKGS; do
    command -v "$cmd" >/dev/null 2>&1 || {
        echo "ERROR: still missing after install: $cmd" >&2
        exit 1
    }
done
