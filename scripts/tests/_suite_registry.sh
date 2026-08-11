#!/bin/bash
# =============================================================================
# Suite registry — single source of truth for API-suite order + named groups
# =============================================================================
#
# Sourced by scripts/tests/run_suite.sh (targeted runner) and
# scripts/tests/run_all_tests.sh (canonical runner) so the suite order and
# group membership are defined exactly once.
#
# Entries are bare suite names (resolved by the runners to
# scripts/tests/test_<name>.sh) or repo-root-relative paths (used as-is, e.g.
# "scripts/integration_test.sh" for the standalone integration smoke).
#
# Pure data — sourcing this file must not run anything.

# Canonical API-suite order (dependency order).  test_async_load and
# test_parallel_hammer are heavy benchmarks and deliberately NOT part of the
# default `api` group.
ORDERED_SUITES=(
    "test_auth"
    "test_welcome"
    "test_backups"
    "test_rate_limit"
    "test_mesh"
    "test_cps"
    "test_iptables_scripts"
    "test_configs"
    "test_peers"
    "test_ipv6"
    "test_peer_jobs"
    "test_peer_jobs_exec"
    "test_awg"
    "test_misc"
    "test_observability"
    "test_sse"
    "test_system"
    "test_infra"
    "test_async_load"
    "test_parallel_hammer"
)

# Named groups for `run_suite.sh --group NAME`.  The `api` group is derived by
# run_suite.sh from ORDERED_SUITES (minus test_async_load/test_parallel_hammer)
# so it can never drift from the canonical order.
declare -A SUITE_GROUPS=(
    # Fast sanity pass: standalone integration smoke + the smallest suites.
    [smoke]="scripts/integration_test.sh test_auth test_welcome test_system"
    # Concurrency/load benchmarks.  In scale mode run_all_tests.sh recreates
    # wiregate before test_parallel_hammer for stability; run_suite.sh keeps
    # that step in the canonical runner.
    [hammer]="test_async_load test_parallel_hammer"
    # Optional long-running load passes (run_all_tests.sh: WG_RUN_STRESS=1 /
    # WG_RUN_MESH_STRESS=1).
    [stress]="test_stress test_mesh_stress"
    # Live Cloudflare Zero Trust integration (REQUIRES real credentials —
    # the suite self-skips unless WG_CF_E2E=1; intentionally NOT in the
    # default ORDERED_SUITES so normal CI never fails on missing creds).
    [cloudflare]="test_cloudflare_tunnel"
)
