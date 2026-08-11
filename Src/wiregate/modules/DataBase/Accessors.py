"""Unified async database accessor — single entry point for all app code.

Usage (app code)::

    from wiregate.modules.DataBase import get_db
    db = await get_db()

Usage (migrations only)::

    from wiregate.modules.DataBase.Accessors import get_db_sync_for_migrations
    db = get_db_sync_for_migrations()
"""

import asyncio
import logging
import threading

from ..Config import DASHBOARD_TYPE
from .SqliteManager import SQLiteDatabaseManager
from .AsyncDataBaseManager import AsyncDatabaseManager

logger = logging.getLogger('wiregate')

# ---------------------------------------------------------------------------
# No-op stub installed when database initialization fails
# ---------------------------------------------------------------------------

class NoOpAsyncManager:
    """Stub returned when the real database manager cannot be created.

    ``__getattr__`` must stay synchronous and return *async* callables: with
    ``async def __getattr__`` plain attribute access hands back an unawaited
    coroutine, so ``await manager.method(...)`` fails with
    ``TypeError: 'coroutine' object is not callable`` (or, if the coroutine is
    awaited first, the sync lambda result gets awaited and fails with
    ``object list can't be used in 'await' expression``).
    """

    # Stub queries return empty rows, so probing with the SQLite syntax is a
    # harmless no-op for dialect-dependent callers.
    dialect = 'sqlite'

    def __getattr__(self, name):
        if name in ('get_all_records', 'get_restricted_peers', 'get_peers',
                     'execute_query', 'get_all_keys', 'get_table_keys',
                     'search_records', 'dump_table', 'get_all_tlspipe_routes',
                     'get_all_wgtcptunnel_routes', 'get_all_cloudflare_tunnels',
                     'import_sql_statements'):
            return _noop_returns_list
        if name in ('search_peer', 'get_peer', 'get_record',
                    'get_tlspipe_route', 'get_wgtcptunnel_route',
                    'get_cloudflare_tunnel'):
            return _noop_returns_none
        if name in ('insert_peer', 'update_peer', 'delete_peer',
                    'create_database', 'drop_database', 'migrate_database',
                    'insert_record', 'update_record', 'delete_record',
                    'create_table', 'drop_table', 'table_exists',
                    'create_jobs_table', 'create_logs_table',
                    'save_tlspipe_route', 'delete_tlspipe_route',
                    'save_wgtcptunnel_route', 'delete_wgtcptunnel_route',
                    'save_cloudflare_tunnel', 'delete_cloudflare_tunnel',
                    'record_brute_force_attempt', 'clear_brute_force_attempts',
                    '_ensure_brute_force_table', '_ensure_tlspipe_routes_table',
                    '_ensure_wgtcptunnel_routes_table',
                    '_ensure_cloudflare_tunnels_table'):
            return _noop_returns_true
        if name == 'cleanup_expired_brute_force':
            return _noop_returns_zero
        if name == 'get_brute_force_attempts':
            return _noop_brute_force_attempts
        if name == 'delete_keys':
            return _noop_delete_keys
        return _noop_returns_none


async def _noop_returns_list(*args, **kwargs):
    return []


async def _noop_returns_none(*args, **kwargs):
    return None


async def _noop_returns_true(*args, **kwargs):
    return True


async def _noop_returns_zero(*args, **kwargs):
    return 0


async def _noop_brute_force_attempts(*args, **kwargs):
    return {'attempts': 0, 'locked_until': None, 'last_attempt': None}


async def _noop_delete_keys(*args, **kwargs):
    return len(args[0]) if args else 0


# ---------------------------------------------------------------------------
# Single global database manager — shared by ALL callers
# ---------------------------------------------------------------------------

_db_manager = None
_db_manager_init_lock = asyncio.Lock()


def _needs_real_manager() -> bool:
    """True when _db_manager is absent or is the NoOp stub."""
    return _db_manager is None or isinstance(_db_manager, NoOpAsyncManager)


async def get_db():
    """Get or create the unified async database manager.

    In **simple** mode returns ``SQLiteDatabaseManager`` (aiosqlite).
    In **scale**  mode returns ``AsyncDatabaseManager`` (asyncpg + redis.asyncio).

    Both managers implement the same async contract documented in
    ``DatabaseManagerInterface``, so callers can ``await db.method()``
    without isinstance checks.
    """
    global _db_manager
    if _needs_real_manager():
        async with _db_manager_init_lock:
            if _needs_real_manager():
                if DASHBOARD_TYPE.lower() == 'simple':
                    logger.info("Using async SQLite database manager (simple mode)")
                    _db_manager = SQLiteDatabaseManager()
                    await _db_manager._init_sqlite()
                else:
                    logger.info("Using async PostgreSQL + Redis database manager (scale mode)")
                    _db_manager = AsyncDatabaseManager()
                    await _db_manager.init_postgres_pool()
                    await _db_manager.init_redis_pool()
    return _db_manager


async def init_db() -> None:
    """Initialize the unified database manager (called from FastAPI lifespan).

    On failure, installs a ``NoOpAsyncManager`` stub so the application can
    continue running with degraded database functionality.
    """
    global _db_manager
    try:
        manager = await get_db()
        if isinstance(manager, SQLiteDatabaseManager):
            logger.info("Async SQLite database manager initialized successfully")
        else:
            logger.info("Async PostgreSQL + Redis database manager initialized successfully")
    except Exception as e:
        logger.error(f"Failed to initialize async database manager: {e}")
        _db_manager = NoOpAsyncManager()


# ---------------------------------------------------------------------------
# Sync accessor for migrations only
# ---------------------------------------------------------------------------

def get_db_sync_for_migrations():
    """Return a sync database manager for use in migrations.py ONLY.

    In **simple** mode returns ``SQLiteDatabaseManager`` (aiosqlite, initialized
    via a worker thread).  In **scale** mode returns ``PostgresSyncMigrator``
    (thin psycopg2 adapter).

    Do NOT use this in async code, routes, jobs, or anywhere else.
    """
    if DASHBOARD_TYPE.lower() == 'simple':
        logger.info("SQLite connection for migrations (simple mode)")
        result = None
        exception = None

        def _init_in_thread():
            nonlocal result, exception
            try:
                loop = asyncio.new_event_loop()
                asyncio.set_event_loop(loop)
                mgr = SQLiteDatabaseManager()
                loop.run_until_complete(mgr._init_sqlite())
                result = mgr
                loop.close()
            except Exception as e:
                exception = e

        thread = threading.Thread(target=_init_in_thread)
        thread.start()
        thread.join()

        if exception:
            raise exception
        return result
    else:
        from .Migrations import PostgresSyncMigrator
        logger.info("PostgreSQL connection for migrations (scale mode)")
        return PostgresSyncMigrator()
