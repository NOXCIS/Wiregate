#!/bin/sh
# Install CI dependencies on Alpine (docker executor) or Debian/Ubuntu (shell executor).
set -eu

PKGS="${CI_DEPS:-bash curl openssl python3}"

if command -v apk >/dev/null 2>&1; then
    # shellcheck disable=SC2086
    apk add --no-cache $PKGS
elif command -v apt-get >/dev/null 2>&1; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # shellcheck disable=SC2086
    apt-get install -y -qq --no-install-recommends $PKGS
else
    echo "No apk/apt-get; assuming deps already installed: $PKGS"
    for pkg in $PKGS; do
        case "$pkg" in
            bash|curl|openssl|python3)
                command -v "$pkg" >/dev/null 2>&1 || {
                    echo "ERROR: required command missing: $pkg" >&2
                    exit 1
                }
                ;;
        esac
    done
fi
