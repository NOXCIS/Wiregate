"""DataBase manager facade — re-exports split submodules.

Existing imports such as ``from wiregate.modules.DataBase.DataBaseManager import
DatabaseAPI`` and ``from wiregate.modules.DataBase import sqlSelect`` must keep
working while the module is split across validation, cursors, migrations,
sqlite_manager, postgres_manager, singletons, configuration_db, and database_api.

---- Async path ----
For FastAPI route handlers use the async dependency::

    from wiregate.modules.Security.fastapi_dependencies import get_async_db
    db = await get_async_db()

This returns a ``SQLiteDatabaseManager`` (simple mode) or ``AsyncDatabaseManager``
(scale mode), both of which are async.

---- Sync path ----
For synchronous code (migrations, startup checks, legacy cursors) use::

    from wiregate.modules.DataBase import get_redis_manager_sync
    db = get_redis_manager_sync()

This returns a ``SQLiteDatabaseManager`` (simple, with async init run in a worker
thread) or ``DatabaseManager`` (scale, fully synchronous psycopg2).
"""

from .validation import (
    SYSTEM_TABLES,
    TABLE_NAME_PATTERN,
    MAX_TABLE_NAME_LENGTH,
    COLUMN_NAME_PATTERN,
    MAX_COLUMN_NAME_LENGTH,
    DatabaseError,
    validate_table_name,
    validate_column_name,
    DatabaseManagerInterface,
)
from .cursors import SQLiteCursor, PostgreSQLCursor
from .migrations import (
    migrate_sqlite_to_postgres,
    migrate_sqlite_file_to_postgres,
    check_and_migrate_sqlite_databases,
)
from .sqlite_manager import SQLiteDatabaseManager
from .postgres_manager import DatabaseManager, NoOpManager
from .singletons import (
    get_redis_manager,
    get_redis_manager_sync,
    get_db_manager_sync,
    sqlSelect,
    sqlUpdate,
)
from .AsyncDataBaseManager import (
    AsyncSQLiteDatabaseManager,
    AsyncDatabaseManager,
    get_async_db_manager,
    init_async_db,
)
from .configuration_db import ConfigurationDatabase
from .database_api import DatabaseAPI
