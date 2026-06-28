#!/bin/bash
# Pin the Rust builder image digest for reproducible builds.
#
# Usage:
#   scripts/pin-rust-image.sh                    # pin default tag (1.90-alpine)
#   scripts/pin-rust-image.sh 1.91-alpine        # pin a different tag
#
# Outputs a ready-to-use FROM line for Dockerfiles and exits 0 on success.
# Requires: docker (with the image already pulled or pull access).
set -euo pipefail

RUST_IMAGE_TAG="${1:-1.90-alpine}"
FULL_IMAGE="rust:${RUST_IMAGE_TAG}"

# Pull the image if not already present
docker pull "$FULL_IMAGE" >&2

# Extract the digest
DIGEST=$(docker inspect --format='{{index .RepoDigests 0}}' "$FULL_IMAGE" 2>/dev/null)

if [ -z "$DIGEST" ]; then
    echo "ERROR: could not resolve digest for $FULL_IMAGE" >&2
    exit 1
fi

# Extract just the sha256:... portion
DIGEST_SHA="${DIGEST#*@}"

echo "FROM ${FULL_IMAGE}@${DIGEST_SHA} AS rust-builder"
