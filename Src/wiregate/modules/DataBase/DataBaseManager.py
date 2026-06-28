"""DataBase manager facade — re-exports split submodules.

Existing imports such as ``from wiregate.modules.DataBase.DataBaseManager import
DatabaseAPI`` must keep working while the module is split across Validation,
SqliteManager, Accessors, PostgresSync, ConfigurationDatabase, and DatabaseAPI.

---- Unified async accessor (preferred) ----
::

    from wiregate.modules.DataBase import get_db
    db = await get_db()

---- Sync path (migrations only) ----
::

    from wiregate.modules.DataBase.Accessors import get_db_sync_for_migrations
    db = get_db_sync_for_migrations()
"""

from .Validation import (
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
from .Migrations import (
    migrate_sqlite_to_postgres,
    migrate_sqlite_file_to_postgres,
    check_and_migrate_sqlite_databases,
)
from .SqliteManager import SQLiteDatabaseManager
from .AsyncDataBaseManager import (
    AsyncSQLiteDatabaseManager,
    AsyncDatabaseManager,
)
from .Accessors import get_db, init_db, get_db_sync_for_migrations
from .ConfigurationDatabase import ConfigurationDatabase
from .DatabaseAPI import DatabaseAPI
