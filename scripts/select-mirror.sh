#!/bin/sh
# Alpine Linux Mirror Selection Script
# Tests multiple mirrors and selects the fastest responding one

set -euo pipefail

VERSION=$(cat /etc/alpine-release | cut -d. -f1,2)
ARCH=$(uname -m)

# Backup original repositories
cp /etc/apk/repositories /etc/apk/repositories.backup

# Short list of well-known HTTPS mirrors.  HTTPS prevents an on-path
# attacker from replacing a (signed-but-stale) APKINDEX with another
# (also-signed-but-stale) one to feed us older vulnerable packages;
# Alpine's stock CA bundle is included in every official image, so
# `wget` validates the cert chain out of the box.
#
# We intentionally do NOT include partner / regional mirrors here:
# the previous list of 40+ HTTP mirrors made the "fastest" mirror
# (rather than the most trustworthy) the build-time source of truth.
MIRRORS="
https://dl-cdn.alpinelinux.org/alpine
https://mirrors.edge.kernel.org/alpine
https://uk.alpinelinux.org/alpine
"

MIRROR_FOUND=0

echo "Testing Alpine mirrors for fastest response..."

for mirror in $MIRRORS; do
    echo "Testing: $mirror"
    if wget -q -T 2 -O /dev/null "$mirror/v${VERSION}/main/${ARCH}/APKINDEX.tar.gz" 2>/dev/null; then
        echo "$mirror/v${VERSION}/main" > /etc/apk/repositories
        echo "$mirror/v${VERSION}/community" >> /etc/apk/repositories
        echo "✓ Selected mirror: $mirror"
        MIRROR_FOUND=1
        break
    else
        echo "✗ Mirror failed or timed out"
    fi
done

if [ "$MIRROR_FOUND" -eq 0 ]; then
    echo "⚠ All mirrors failed, using default repositories"
    mv /etc/apk/repositories.backup /etc/apk/repositories
fi

echo "Updating APK cache..."
if ! apk update; then
    echo "⚠ APK update failed, but continuing with build..."
    echo "This may be due to temporary network issues."
fi

