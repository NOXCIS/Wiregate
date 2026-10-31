#!/bin/sh
# Resolve Rust toolchain homes OUTSIDE the runner build dir.
#
# Keeping CARGO_HOME/RUSTUP_HOME under $CI_PROJECT_DIR re-downloads a full
# stable toolchain into the builds volume every pipeline and refills the host
# disk nightly (ENOSPC wipeout, Aug 20-22 2026). A shared per-runner root
# survives build-slot GC, is reused across pipelines and branches, and keeps
# multi-GB toolchains out of job cache archives.
#
# Source this from any job that needs cargo/rustup:
#   . .gitlab/ci/rust-env.sh
# Falls back to the legacy project-local layout when the shared root is not
# writable (unprovisioned runner), so jobs never hard-fail on relocation.

WG_CI_RUST_ROOT="${WG_CI_RUST_ROOT:-/opt/wg-ci/rust}"

if mkdir -p "${WG_CI_RUST_ROOT}/cargo" "${WG_CI_RUST_ROOT}/rustup" 2>/dev/null &&
   [ -w "${WG_CI_RUST_ROOT}/cargo" ] && [ -w "${WG_CI_RUST_ROOT}/rustup" ]; then
    CARGO_HOME="${WG_CI_RUST_ROOT}/cargo"
    RUSTUP_HOME="${WG_CI_RUST_ROOT}/rustup"
else
    echo "WARN: ${WG_CI_RUST_ROOT} not writable — falling back to project-local rust homes." >&2
    echo "      Provision the runner host (see .gitlab/ci/setup-secondary-shell-runner-host.sh)" >&2
    echo "      or set WG_CI_RUST_ROOT to a writable per-runner path." >&2
    CARGO_HOME="${CI_PROJECT_DIR}/.cargo"
    RUSTUP_HOME="${CI_PROJECT_DIR}/.rustup"
fi

export CARGO_HOME RUSTUP_HOME

# One shared build directory for every host job. The shell runner has four
# build slots; per-slot target dirs duplicated multi-GB artifacts and filled
# the 38 GB disk mid-pipeline. Jobs are serialized per runner by resource_group,
# so a single warm target keeps builds incremental without the duplication.
WG_CI_CARGO_TARGET_DIR="${WG_CI_CARGO_TARGET_DIR:-${WG_CI_RUST_ROOT}/target}"
if mkdir -p "${WG_CI_CARGO_TARGET_DIR}" 2>/dev/null &&
   [ -w "${WG_CI_CARGO_TARGET_DIR}" ]; then
    CARGO_TARGET_DIR="${WG_CI_CARGO_TARGET_DIR}"
    export CARGO_TARGET_DIR
fi

# Install stable only when absent — with a shared home the nightly
# rustup-init re-sync is pure disk churn.
if [ ! -x "${CARGO_HOME}/bin/cargo" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
        RUSTUP_INIT_SKIP_PATH_CHECK=yes sh -s -- -y --no-modify-path --default-toolchain stable
fi

export PATH="${CARGO_HOME}/bin:${PATH}"
