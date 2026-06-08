"""Global database manager singleton and SQL compatibility helpers.

Extracted from DataBaseManager.py. Re-exported there so existing
``from ...DataBaseManager import get_redis_manager`` keeps working.
"""

import asyncio
import logging
import threading

from ..Config import DASHBOARD_TYPE
from .cursors import SQLiteCursor, PostgreSQLCursor
from .postgres_manager import DatabaseManager, NoOpManager
from .sqlite_manager import SQLiteDatabaseManager

logger = logging.getLogger('wiregate')


# Global database manager instance
_db_manager = None
_db_manager_init_lock = asyncio.Lock()


def _needs_real_manager() -> bool:
    """True when _db_manager is absent or is the NoOp stub."""
    return _db_manager is None or isinstance(_db_manager, NoOpManager)


async def get_redis_manager():
    """Get or create global database manager instance based on DASHBOARD_TYPE (async).

    If a previous attempt failed and installed a ``NoOpManager``, this
    function treats it as uninitialized and retries — so a transient
    startup failure does not permanently disable the database layer.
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
                    logger.info("Using PostgreSQL + Redis database manager (scale mode)")
                    _db_manager = DatabaseManager()
    return _db_manager


def get_redis_manager_sync():
    """Get or create the global database manager synchronously.

    For **scale** mode (PostgreSQL) the manager's constructor is fully
    synchronous, so we create and return it directly.  For **simple**
    mode (SQLite / aiosqlite) connection setup requires an event loop;
    we run it in a dedicated one-shot thread so callers are not blocked
    by a running async loop in the main thread.
    """
    global _db_manager
    if not _needs_real_manager():
        return _db_manager

    if DASHBOARD_TYPE.lower() != 'simple':
        # PostgreSQL — constructor is synchronous
        logger.info("Using PostgreSQL + Redis database manager (scale mode, sync)")
        _db_manager = DatabaseManager()
        return _db_manager

    # SQLite — aiosqlite.connect() is async, run in a worker thread
    logger.info("Using SQLite database manager (simple mode, sync)")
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
    _db_manager = result
    return _db_manager


def get_db_manager_sync():
    """
    Alias for get_redis_manager_sync() with a more intuitive name.
    Returns the appropriate database manager (SQLite or PostgreSQL) synchronously.
    """
    return get_redis_manager_sync()


# Compatibility functions for existing code
async def sqlSelect(query: str, params: tuple = None):
    """SQL SELECT compatibility function (async)"""
    manager = await get_redis_manager()
    if isinstance(manager, SQLiteDatabaseManager):
        # For SQLite, return a cursor-like object for compatibility
        return await SQLiteCursor.create_async(query, params)
    else:
        # For PostgreSQL, return cursor
        return PostgreSQLCursor(query, params)

async def sqlUpdate(query: str, params: tuple = None) -> bool:
    """SQL UPDATE/INSERT/DELETE compatibility function (async)"""
    manager = await get_redis_manager()
    
    if isinstance(manager, SQLiteDatabaseManager):
        # For SQLite, convert PostgreSQL-style %s placeholders to ? placeholders
        try:
            sqlite_query = query.replace('%s', '?')
            if manager.conn is None:
                await manager._init_sqlite()
            await manager.conn.execute(sqlite_query, params or ())
            await manager.conn.commit()
            return True
        except Exception as e:
            logger.error(f"SQLite query execution failed: {e}")
            return False
    else:
        # For PostgreSQL, use existing logic
        # Note: PostgreSQL connection has autocommit=True, so commit is automatic
        try:
            # Check if manager is a NoOpManager (fallback when initialization fails)
            if manager.__class__.__name__ == 'NoOpManager':
                logger.error("Database manager initialization failed - cannot execute SQL update")
                return False
            
            # Validate that postgres_conn exists and is a connection object, not a function
            if not hasattr(manager, 'postgres_conn'):
                logger.error("DatabaseManager.postgres_conn attribute not found")
                return False
            
            postgres_conn = manager.postgres_conn
            # Check if it's actually a connection object (has 'cursor' method)
            # If it's a function/callable but not a connection, that's an error
            if callable(postgres_conn) and not hasattr(postgres_conn, 'cursor'):
                logger.error(f"DatabaseManager.postgres_conn is a function, not a connection object. Database manager may not be properly initialized.")
                return False
            if not hasattr(postgres_conn, 'cursor') or not callable(getattr(postgres_conn, 'cursor', None)):
                logger.error(f"DatabaseManager.postgres_conn is not a valid connection object (type: {type(postgres_conn)})")
                return False
            
            with postgres_conn.cursor() as cursor:
                # Ensure params is a tuple or list, and handle None values properly
                if params is None:
                    params = ()
                elif not isinstance(params, (tuple, list)):
                    params = (params,)
                cursor.execute(query, params)
                # Commit is not needed with autocommit=True, but explicit commit ensures consistency
                if hasattr(postgres_conn, 'autocommit') and not postgres_conn.autocommit:
                    postgres_conn.commit()
                return True
        except Exception as e:
            logger.error(f"PostgreSQL query execution failed: {e}")
            if hasattr(manager, 'postgres_conn') and hasattr(manager.postgres_conn, 'autocommit'):
                postgres_conn = manager.postgres_conn
                if not postgres_conn.autocommit:
                    postgres_conn.rollback()
            return False

# Database singletons are initialized from the FastAPI lifespan (init_async_db)
# or lazily on first use via get_redis_manager(). Eager import-time init was
# removed because it keeps a SQLite connection open and deadlocks Alembic
# ``upgrade head`` against the same wgdashboard.db file during startup.
