"""Isolated import smoke-test harness (dev/CI use only).

Imports each target module in its OWN subprocess with a timeout so that a
module with heavy import-time side effects (threads, network) cannot hang the
whole run, and a crash in one module does not abort the others. Intended to be
run inside the base_dependencies container image where all runtime deps are
installed:

    docker run --rm -i -v "$PWD/Src:/app:ro" -w /tmp -e PYTHONPATH=/app \
        wiregate-test-deps /build/venv/bin/python /app/import_check.py

Integration boot checkpoint (privileged source boot, curl health — Core /
DashboardConfig cannot import-smoke-test due to module-load singletons):

    rm -rf /tmp/wg-boot-db && mkdir -p /tmp/wg-boot-db /tmp/wg
    docker rm -f wiregate-boot-test 2>/dev/null
    docker run -d --name wiregate-boot-test --network wiregate-test \\
      --cap-add NET_ADMIN \\
      -v "$PWD/Src:/app:ro" -v /tmp/wg-boot-db:/data -v /tmp/wg:/tmp/wg \\
      -p 16060:16060 -w /app \\
      -e PYTHONPATH=/app -e CONFIGURATION_PATH=/data \\
      -e WGD_CONF_PATH=/tmp/wg -e REDIS_HOST=wiregate-test-redis \\
      -e REDIS_PASSWORD= -e DASHBOARD_TYPE=simple -e DASHBOARD_MODE=development \\
      -e WGD_REMOTE_ENDPOINT_PORT=16060 \\
      wiregate-test-deps /build/venv/bin/python wiregate.py --loglevel INFO
    sleep 25
    curl -sk -o /dev/null -w '%{http_code}\\n' https://127.0.0.1:16060/api/health
    docker rm -f wiregate-boot-test

Exit code 0 only if every module imports cleanly within the timeout.
"""

import os
import subprocess
import sys

PYTHON = sys.executable
TIMEOUT = 30  # seconds per module

# Modules that import cleanly in an isolated process and form a stable PASS
# gate for the DataBase-package split work.
MODULES = [
    "wiregate.modules.Config",
    "wiregate.modules.DataBase.DataBaseManager",
    "wiregate.modules.DataBase.AsyncDataBaseManager",
    "wiregate.modules.DataBase",
]

# These block *during* import because DashboardConfig instantiates a singleton
# at module load that runs asyncio.run(...) (API-key bootstrap). They cannot be
# import-smoke-tested in isolation and must be validated via the full
# privileged container boot instead. Listed here for documentation only.
BLOCKED_BY_IMPORT_SIDE_EFFECTS = [
    "wiregate.modules.DashboardConfig",
    "wiregate.modules.Core",
    "wiregate.routes.core_api",
]


def check(mod: str) -> tuple[bool, str]:
    # os._exit(0) right after a successful import: several modules start
    # non-daemon background threads at import time, so a plain `python -c
    # "import X"` would hang at interpreter shutdown even though the import
    # itself succeeded. We only care here whether the import raises.
    src = f"import {mod}\nimport os\nos._exit(0)"
    try:
        proc = subprocess.run(
            [PYTHON, "-c", src],
            capture_output=True,
            text=True,
            timeout=TIMEOUT,
        )
    except subprocess.TimeoutExpired:
        return False, f"TIMEOUT after {TIMEOUT}s (likely import-time side effect)"
    if proc.returncode == 0:
        return True, ""
    tail = (proc.stderr.strip().splitlines() or ["<no stderr>"])[-1]
    return False, tail


# Public API that DataBaseManager (and the DataBase package) must keep exporting
# while the 3500-line module is split into submodules. Guards against an export
# silently disappearing during a move.
DBMGR_CONTRACT = {
    "ConfigurationDatabase", "DatabaseAPI", "DatabaseError", "DatabaseManager",
    "DatabaseManagerInterface",
    "NoOpManager", "PostgreSQLCursor", "SQLiteCursor", "SQLiteDatabaseManager",
    "SYSTEM_TABLES", "TABLE_NAME_PATTERN", "COLUMN_NAME_PATTERN",
    "MAX_COLUMN_NAME_LENGTH", "MAX_TABLE_NAME_LENGTH",
    "check_and_migrate_sqlite_databases", "get_db_manager_sync",
    "get_redis_manager", "get_redis_manager_sync",
    "migrate_sqlite_file_to_postgres", "migrate_sqlite_to_postgres",
    "sqlSelect", "sqlUpdate", "validate_column_name", "validate_table_name",
    # Async path (added during DB stack consolidation)
    "AsyncSQLiteDatabaseManager", "AsyncDatabaseManager",
    "get_async_db_manager", "init_async_db",
}
PKG_CONTRACT = [
    "DatabaseManager", "SQLiteDatabaseManager", "DatabaseError",
    "DatabaseManagerInterface",
    "validate_table_name", "get_redis_manager", "get_redis_manager_sync",
    "get_db_manager_sync",
    "sqlSelect", "sqlUpdate",
    "PostgreSQLCursor", "SQLiteCursor",
    "ConfigurationDatabase", "check_and_migrate_sqlite_databases",
    "NoOpManager",
    # Async path (added during DB stack consolidation)
    "AsyncSQLiteDatabaseManager", "AsyncDatabaseManager",
    "get_async_db_manager", "init_async_db",
]

CORE_CONTRACT = {
    "Configuration", "Configurations", "DashboardConfig", "Peer",
    "InitWireguardConfigurationsList", "InitRateLimits", "InitTlsPipeServers",
    "StopAllTlsPipeServers", "WireGuardTrafficMonitor", "TRAFFIC_MONITOR",
    "cleanup_orphaned_configurations", "refresh_all_public_keys",
}

CORE_CONTRACT_SRC = (
    "import sys\n"
    "import wiregate.modules.Core as m\n"
    f"missing = sorted({CORE_CONTRACT!r} - set(dir(m)))\n"
    "sys.stdout.write(repr(missing))\n"
    "sys.stdout.flush()\n"
    "import os; os._exit(0)\n"
)

CONTRACT_SRC = (
    "import sys\n"
    "import wiregate.modules.DataBase.DataBaseManager as m\n"
    "import wiregate.modules.DataBase as pkg\n"
    f"missing = sorted({DBMGR_CONTRACT!r} - set(dir(m)))\n"
    f"pkg_missing = sorted(n for n in {PKG_CONTRACT!r} if not hasattr(pkg, n))\n"
    "sys.stdout.write(repr((missing, pkg_missing)))\n"
    "sys.stdout.flush()\n"
    "import os; os._exit(0)\n"
)


def check_contract() -> tuple[bool, str]:
    try:
        proc = subprocess.run(
            [PYTHON, "-c", CONTRACT_SRC],
            capture_output=True, text=True, timeout=TIMEOUT,
        )
    except subprocess.TimeoutExpired:
        return False, f"TIMEOUT after {TIMEOUT}s"
    if proc.returncode != 0:
        return False, (proc.stderr.strip().splitlines() or ["<no stderr>"])[-1]
    try:
        missing, pkg_missing = eval(proc.stdout.strip())
    except Exception:
        return False, f"unparseable output: {proc.stdout!r}"
    if missing or pkg_missing:
        return False, f"missing from DataBaseManager={missing} from package={pkg_missing}"
    return True, ""


def check_core_contract() -> tuple[bool, str]:
    try:
        proc = subprocess.run(
            [PYTHON, "-c", CORE_CONTRACT_SRC],
            capture_output=True, text=True, timeout=TIMEOUT,
            env={
                **dict(os.environ),
                "CONFIGURATION_PATH": os.environ.get("IMPORT_CHECK_CONFIG_PATH", "/tmp"),
                "REDIS_PASSWORD": os.environ.get("REDIS_PASSWORD", ""),
                "WGD_CONF_PATH": os.environ.get("WGD_CONF_PATH", "/tmp/wg"),
                "DASHBOARD_TYPE": os.environ.get("DASHBOARD_TYPE", "simple"),
            },
        )
    except subprocess.TimeoutExpired:
        return False, f"TIMEOUT after {TIMEOUT}s"
    if proc.returncode != 0:
        return False, (proc.stderr.strip().splitlines() or ["<no stderr>"])[-1]
    try:
        missing = eval(proc.stdout.strip())
    except Exception:
        return False, f"unparseable output: {proc.stdout!r}"
    if missing:
        return False, f"missing from Core={missing}"
    return True, ""


def main() -> int:
    ok = True
    for mod in MODULES:
        passed, detail = check(mod)
        if passed:
            print(f"OK   {mod}", flush=True)
        else:
            ok = False
            print(f"FAIL {mod}: {detail}", flush=True)
    passed, detail = check_contract()
    if passed:
        print("OK   DataBaseManager export contract", flush=True)
    else:
        ok = False
        print(f"FAIL DataBaseManager export contract: {detail}", flush=True)
    passed, detail = check_core_contract()
    if passed:
        print("OK   Core export contract", flush=True)
    else:
        ok = False
        print(f"FAIL Core export contract: {detail}", flush=True)
    print("IMPORT_CHECK_RESULT:", "PASS" if ok else "FAIL", flush=True)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
