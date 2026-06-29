#!/bin/sh
# Install CI dependencies on Alpine (docker executor) or Debian/Ubuntu (shell executor).
set -eu

PKGS="${CI_DEPS:-bash curl openssl python3}"

verify_cmds() {
    echo "Verifying required commands: $PKGS"
    for pkg in $PKGS; do
        case "$pkg" in
            bash) cmd=bash ;;
            curl) cmd=curl ;;
            openssl) cmd=openssl ;;
            python3) cmd=python3 ;;
            findutils) cmd=find ;;
            *)
                echo "WARN: unknown CI_DEPS entry: $pkg" >&2
                continue
                ;;
        esac
        command -v "$cmd" >/dev/null 2>&1 || {
            echo "ERROR: required command missing: $cmd (from $pkg)" >&2
            exit 1
        }
    done
}

if command -v apk >/dev/null 2>&1; then
    # shellcheck disable=SC2086
    apk add --no-cache $PKGS
elif command -v apt-get >/dev/null 2>&1 && [ "$(id -u)" = "0" ]; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # shellcheck disable=SC2086
    apt-get install -y -qq --no-install-recommends $PKGS
else
    echo "Skipping package install (non-root shell or pre-provisioned host)."
    verify_cmds
fi
