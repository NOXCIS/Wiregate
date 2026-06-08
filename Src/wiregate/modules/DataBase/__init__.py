"""
DataBase module package for WireGate
=====================================

Contains database management, Redis operations, and SQL compatibility.

Sync path (migrations, startup, legacy cursors)::

    from wiregate.modules.DataBase import get_redis_manager_sync, DatabaseManager
    db = get_redis_manager_sync()

Async path (FastAPI routes, lifespan)::

    from wiregate.modules.DataBase.AsyncDataBaseManager import get_async_db_manager
    db = await get_async_db_manager()

---- Manager types ----
==================== =========== =====================================
Class                Sync/Async  Backend
==================== =========== =====================================
SQLiteDatabaseManager  async     aiosqlite (simple mode)
DatabaseManager        sync      psycopg2 + redis (scale mode)
AsyncDatabaseManager   async     asyncpg + redis.asyncio (scale mode)
==================== =========== =====================================

``AsyncSQLiteDatabaseManager`` is an alias for ``SQLiteDatabaseManager``
(they were identical duplicates before the consolidation).
"""

from .DataBaseManager import (
    # --- Synchronous / mixed path ---
    DatabaseManager,
    NoOpManager,
    SQLiteDatabaseManager,
    get_redis_manager,
    get_redis_manager_sync,
    get_db_manager_sync,
    sqlSelect,
    sqlUpdate,

    # --- Async path ---
    AsyncSQLiteDatabaseManager,
    AsyncDatabaseManager,
    get_async_db_manager,
    init_async_db,

    # --- Validation & cursors ---
    DatabaseError,
    DatabaseManagerInterface,
    validate_table_name,
    validate_column_name,
    SYSTEM_TABLES,
    TABLE_NAME_PATTERN,
    MAX_TABLE_NAME_LENGTH,
    COLUMN_NAME_PATTERN,
    MAX_COLUMN_NAME_LENGTH,
    SQLiteCursor,
    PostgreSQLCursor,

    # --- Migrations ---
    migrate_sqlite_to_postgres,
    migrate_sqlite_file_to_postgres,
    check_and_migrate_sqlite_databases,

    # --- Domain helpers ---
    ConfigurationDatabase,
    DatabaseAPI,
)

__all__ = [
    # Sync managers & accessors
    'DatabaseManager',
    'NoOpManager',
    'SQLiteDatabaseManager',
    'get_redis_manager',
    'get_redis_manager_sync',
    'get_db_manager_sync',
    'sqlSelect',
    'sqlUpdate',

    # Async managers & accessors
    'AsyncSQLiteDatabaseManager',
    'AsyncDatabaseManager',
    'get_async_db_manager',
    'init_async_db',

    # Validation & shared interface
    'DatabaseError',
    'DatabaseManagerInterface',
    'validate_table_name',
    'validate_column_name',
    'SYSTEM_TABLES',
    'TABLE_NAME_PATTERN',
    'MAX_TABLE_NAME_LENGTH',
    'COLUMN_NAME_PATTERN',
    'MAX_COLUMN_NAME_LENGTH',

    # Cursors
    'SQLiteCursor',
    'PostgreSQLCursor',

    # Migrations
    'migrate_sqlite_to_postgres',
    'migrate_sqlite_file_to_postgres',
    'check_and_migrate_sqlite_databases',

    # Domain
    'ConfigurationDatabase',
    'DatabaseAPI',
]
