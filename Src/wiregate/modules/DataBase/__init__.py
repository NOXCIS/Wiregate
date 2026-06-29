"""
DataBase module package for WireGate
=====================================

Unified async database access.  All app code uses the single ``get_db()``
accessor (from ``Accessors.py``).  Sync access is limited to ``Migrations.py``
via ``get_db_sync_for_migrations()``.

---- Quick start ----

    from wiregate.modules.DataBase import get_db
    db = await get_db()

---- Manager types ----
==================== =========== =====================================
Class                Sync/Async  Backend
==================== =========== =====================================
SQLiteDatabaseManager  async     aiosqlite (simple mode)
AsyncDatabaseManager async     asyncpg + redis.asyncio (scale mode)
==================== =========== =====================================

``AsyncSQLiteDatabaseManager`` is an alias for ``SQLiteDatabaseManager``.
"""

from .DataBaseManager import (
    SQLiteDatabaseManager,
    AsyncSQLiteDatabaseManager,
    AsyncDatabaseManager,
    DatabaseError,
    DatabaseManagerInterface,
    validate_table_name,
    validate_column_name,
    SYSTEM_TABLES,
    TABLE_NAME_PATTERN,
    MAX_TABLE_NAME_LENGTH,
    COLUMN_NAME_PATTERN,
    MAX_COLUMN_NAME_LENGTH,
    migrate_sqlite_to_postgres,
    migrate_sqlite_file_to_postgres,
    check_and_migrate_sqlite_databases,
    ConfigurationDatabase,
    DatabaseAPI,
)

from .Accessors import get_db, init_db  # noqa: E402

__all__ = [
    'get_db',
    'init_db',
    'SQLiteDatabaseManager',
    'AsyncSQLiteDatabaseManager',
    'AsyncDatabaseManager',
    'DatabaseError',
    'DatabaseManagerInterface',
    'validate_table_name',
    'validate_column_name',
    'SYSTEM_TABLES',
    'TABLE_NAME_PATTERN',
    'MAX_TABLE_NAME_LENGTH',
    'COLUMN_NAME_PATTERN',
    'MAX_COLUMN_NAME_LENGTH',
    'migrate_sqlite_to_postgres',
    'migrate_sqlite_file_to_postgres',
    'check_and_migrate_sqlite_databases',
    'ConfigurationDatabase',
    'DatabaseAPI',
]
