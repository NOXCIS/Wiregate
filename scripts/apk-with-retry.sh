#!/bin/sh
set -euo pipefail
# Retry apk on transient DNS during image builds (e.g. "DNS: transient error").
i=1
until apk "$@"; do
  if [ "$i" -ge 5 ]; then
    echo "apk failed after 5 attempts: apk $*"
    exit 1
  fi
  echo "apk attempt $i failed, retrying in 15s..."
  i=$((i + 1))
  sleep 15
done
