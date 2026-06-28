"""SQLite → PostgreSQL migration helpers.

Uses ``get_db_sync_for_migrations()`` from ``Accessors.py`` for synchronous
database access (the async pool is not yet warm during migration).
"""

import logging
import os
import shutil
import sqlite3
from datetime import datetime
from typing import Any, Dict, List, Optional

import psycopg2
import psycopg2.extras

from ..Config import (
    DASHBOARD_TYPE,
    postgres_host, postgres_port, postgres_db, postgres_user,
    postgres_password, postgres_ssl_mode,
)
from .Validation import validate_table_name

logger = logging.getLogger('wiregate')


def _get_db():
    """Lazy-import the sync migrator — avoids circular imports at module level."""
    from .Accessors import get_db_sync_for_migrations
    return get_db_sync_for_migrations()


def migrate_sqlite_to_postgres():
    """Migrate any existing SQLite databases to PostgreSQL"""
    logger.info("Checking for SQLite databases to migrate...")

    try:
        db_manager = _get_db()

        if db_manager.is_migration_completed('sqlite_to_postgres'):
            migration_info = db_manager.get_migration_info('sqlite_to_postgres')
            logger.info(
                "SQLite to PostgreSQL migration already completed at %s",
                migration_info.get('timestamp', 'unknown time'),
            )
            return 0

    except Exception as e:
        logger.error(f"Error checking migration status: {e}")

    sqlite_patterns = [
        "wgdashboard.db",
        "wgdashboard_job.db",
        "wgdashboard_log.db",
    ]

    db_locations = [
        "./db/",
        "./Src/db/",
        "/etc/wireguard/",
        os.path.expanduser("~/.wiregate/"),
    ]

    migrated_count = 0
    found_databases = []

    for location in db_locations:
        if not os.path.exists(location):
            continue

        for pattern in sqlite_patterns:
            sqlite_path = os.path.join(location, pattern)
            if os.path.exists(sqlite_path):
                found_databases.append(sqlite_path)

    if not found_databases:
        logger.info("No SQLite databases found to migrate")
        return 0

    logger.info(f"Found {len(found_databases)} SQLite databases to migrate")

    for sqlite_path in found_databases:
        try:
            logger.info(f"Migrating SQLite database: {sqlite_path}")
            if migrate_sqlite_file_to_postgres(sqlite_path):
                migrated_count += 1
                logger.info(f"Successfully migrated {sqlite_path}")
            else:
                logger.warning(f"Failed to migrate {sqlite_path}")
        except Exception as e:
            logger.error(f"Error migrating {sqlite_path}: {e}")

    if migrated_count > 0:
        try:
            db_manager = _get_db()
            db_manager.set_migration_flag('sqlite_to_postgres', f"{migrated_count} databases")
            logger.info(
                "Migration completed: %s SQLite databases migrated to PostgreSQL",
                migrated_count,
            )
        except Exception as e:
            logger.error(f"Failed to set migration flag: {e}")
    else:
        logger.info("No SQLite databases were migrated")

    return migrated_count


def migrate_sqlite_file_to_postgres(sqlite_path: str) -> bool:
    """Migrate a specific SQLite file to PostgreSQL"""
    try:
        db_manager = _get_db()

        file_basename = os.path.basename(sqlite_path)
        migration_key = f"sqlite_file_{file_basename}"

        if db_manager.is_migration_completed(migration_key):
            migration_info = db_manager.get_migration_info(migration_key)
            logger.info(
                "SQLite file %s already migrated at %s",
                sqlite_path,
                migration_info.get('timestamp', 'unknown time'),
            )
            return True

        sqlite_conn = sqlite3.connect(sqlite_path)
        sqlite_cursor = sqlite_conn.cursor()

        sqlite_cursor.execute("SELECT name FROM sqlite_master WHERE type='table';")
        tables = [row[0] for row in sqlite_cursor.fetchall()]

        if not tables:
            logger.warning(f"No tables found in {sqlite_path}")
            sqlite_conn.close()
            return False

        migrated_tables = 0
        total_records = 0

        for table_name in tables:
            try:
                try:
                    safe_table_name = validate_table_name(table_name)
                except ValueError:
                    logger.warning(f"Skipping invalid table name during migration: {table_name}")
                    continue

                sqlite_cursor.execute(f"PRAGMA table_info({safe_table_name})")
                columns = sqlite_cursor.fetchall()

                schema = {}
                for col in columns:
                    col_name = col[1]
                    col_type = col[2]

                    if 'INT' in col_type.upper():
                        schema[col_name] = 'INTEGER'
                    elif 'REAL' in col_type.upper() or 'FLOAT' in col_type.upper():
                        schema[col_name] = 'FLOAT'
                    else:
                        schema[col_name] = 'VARCHAR'

                if not db_manager.table_exists(safe_table_name):
                    db_manager.create_table(safe_table_name, schema)

                sqlite_cursor.execute(f'SELECT * FROM "{safe_table_name}"')
                rows = sqlite_cursor.fetchall()

                for row in rows:
                    record_data = {}
                    for i, col in enumerate(columns):
                        col_name = col[1]
                        value = row[i]

                        if value is None:
                            if 'INT' in col[2].upper():
                                record_data[col_name] = 0
                            elif 'REAL' in col[2].upper() or 'FLOAT' in col[2].upper():
                                record_data[col_name] = 0.0
                            else:
                                record_data[col_name] = ""
                        else:
                            record_data[col_name] = value

                    record_id = str(record_data[columns[0][1]])
                    db_manager.insert_record(table_name, record_id, record_data)

                migrated_tables += 1
                total_records += len(rows)
                logger.info(f"Migrated table {table_name}: {len(rows)} records")

            except Exception as e:
                logger.error(f"Error migrating table {table_name}: {e}")
                continue

        sqlite_conn.close()

        if migrated_tables > 0:
            try:
                db_manager.set_migration_flag(migration_key, sqlite_path)
                logger.info(f"Set migration flag for {sqlite_path}")
            except Exception as e:
                logger.warning(f"Failed to set migration flag for {sqlite_path}: {e}")

            backup_path = f"{sqlite_path}.migrated_backup"
            try:
                shutil.copy2(sqlite_path, backup_path)
                logger.info(f"Created backup of original SQLite file: {backup_path}")
            except Exception as e:
                logger.warning(f"Could not create backup: {e}")

            logger.info(
                f"Successfully migrated {sqlite_path}: {migrated_tables} tables, {total_records} records"
            )
            return True

        logger.warning(f"No tables were migrated from {sqlite_path}")
        return False

    except Exception as e:
        logger.error(f"Error migrating SQLite file {sqlite_path}: {e}")
        return False


def check_and_migrate_sqlite_databases():
    """Check for and migrate SQLite databases during startup"""
    try:
        if DASHBOARD_TYPE.lower() == 'simple':
            logger.info("Simple mode detected, using SQLite database directly")
            return False

        db_manager = _get_db()
        if db_manager is None:
            logger.warning("Database manager not available, skipping SQLite migration")
            return False

        db_manager.postgres_conn.cursor().execute("SELECT 1")

        if db_manager.is_migration_completed('sqlite_to_postgres'):
            migration_info = db_manager.get_migration_info('sqlite_to_postgres')
            logger.info(
                "SQLite to PostgreSQL migration already completed at %s",
                migration_info.get('timestamp', 'unknown time'),
            )
            return True

        migrated_count = migrate_sqlite_to_postgres()
        return migrated_count > 0

    except Exception as e:
        logger.error(f"Error during SQLite migration check: {e}")
        return False


class PostgresSyncMigrator:
    """Thin synchronous PostgreSQL adapter for migrations only (psycopg2)."""

    def __init__(self, postgres_config=None):
        config = postgres_config or {
            'host': postgres_host,
            'port': postgres_port,
            'database': postgres_db,
            'user': postgres_user,
            'password': postgres_password,
            'sslmode': postgres_ssl_mode,
        }
        self.postgres_conn = psycopg2.connect(**config)
        self.postgres_conn.autocommit = True

    def table_exists(self, table_name: str) -> bool:
        safe_table_name = validate_table_name(table_name)
        with self.postgres_conn.cursor() as cursor:
            cursor.execute(
                "SELECT EXISTS (SELECT FROM information_schema.tables "
                "WHERE table_schema = 'public' AND table_name = %s)",
                (safe_table_name,),
            )
            return cursor.fetchone()[0]

    def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        safe_table_name = validate_table_name(table_name)
        columns = []
        for col_name, col_type in schema.items():
            col_type_upper = col_type.upper()
            if col_name == 'id' or 'PRIMARY KEY' in col_type_upper:
                columns.append(f'"{col_name}" VARCHAR PRIMARY KEY')
            elif 'INT' in col_type_upper:
                pg_type = 'INTEGER'
                if 'DEFAULT' in col_type_upper:
                    default_match = col_type.split('DEFAULT')
                    pg_type = f"INTEGER DEFAULT {default_match[1].strip()}"
                columns.append(f'"{col_name}" {pg_type}')
            elif 'FLOAT' in col_type_upper or 'REAL' in col_type_upper:
                columns.append(f'"{col_name}" REAL')
            elif 'DATETIME' in col_type_upper or 'TIMESTAMP' in col_type_upper:
                pg_type = 'TIMESTAMP'
                if 'DEFAULT CURRENT_TIMESTAMP' in col_type_upper:
                    pg_type = 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
                columns.append(f'"{col_name}" {pg_type}')
            else:
                pg_type = 'TEXT'
                if 'NOT NULL' in col_type_upper:
                    pg_type = 'TEXT NOT NULL'
                columns.append(f'"{col_name}" {pg_type}')
        create_sql = f'CREATE TABLE IF NOT EXISTS "{safe_table_name}" ({", ".join(columns)})'
        with self.postgres_conn.cursor() as cursor:
            cursor.execute(create_sql)
        return True

    def insert_record(self, table_name: str, record_id: str,
                      data: Dict[str, Any], key_column: str = "id") -> bool:
        safe_table_name = validate_table_name(table_name)
        columns = list(data.keys())
        values = list(data.values())
        placeholders = ['%s'] * len(values)
        col_list = ", ".join(f'"{col}"' for col in columns)
        update_set = ", ".join(
            f'"{col}" = EXCLUDED."{col}"' for col in columns if col != key_column
        )
        with self.postgres_conn.cursor() as cursor:
            insert_sql = (
                f'INSERT INTO "{safe_table_name}" ({col_list}) '
                f'VALUES ({", ".join(placeholders)}) '
                f'ON CONFLICT ("{key_column}") DO UPDATE SET {update_set}'
            )
            cursor.execute(insert_sql, values)
        return True

    def _ensure_migrations_table(self):
        with self.postgres_conn.cursor() as cursor:
            cursor.execute("""
                CREATE TABLE IF NOT EXISTS wiregate_migrations (
                    migration_type VARCHAR PRIMARY KEY,
                    completed BOOLEAN NOT NULL DEFAULT FALSE,
                    timestamp TIMESTAMP NOT NULL,
                    source_path TEXT,
                    version VARCHAR NOT NULL DEFAULT '1.0'
                )
            """)

    def set_migration_flag(self, migration_type: str, source_path: str = None) -> bool:
        self._ensure_migrations_table()
        with self.postgres_conn.cursor() as cursor:
            cursor.execute(
                "INSERT INTO wiregate_migrations "
                "(migration_type, completed, timestamp, source_path, version) "
                "VALUES (%s, %s, %s, %s, %s) "
                "ON CONFLICT (migration_type) DO UPDATE SET "
                "completed = EXCLUDED.completed, "
                "timestamp = EXCLUDED.timestamp, "
                "source_path = EXCLUDED.source_path, "
                "version = EXCLUDED.version",
                (migration_type, True, datetime.now(), source_path or '', '1.0'),
            )
        return True

    def is_migration_completed(self, migration_type: str) -> bool:
        with self.postgres_conn.cursor() as cursor:
            cursor.execute(
                "SELECT completed FROM wiregate_migrations WHERE migration_type = %s",
                (migration_type,),
            )
            result = cursor.fetchone()
            return result[0] if result else False

    def get_migration_info(self, migration_type: str) -> Optional[Dict[str, Any]]:
        with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
            cursor.execute(
                "SELECT * FROM wiregate_migrations WHERE migration_type = %s",
                (migration_type,),
            )
            row = cursor.fetchone()
            return dict(row) if row else None

    def reset_migration_flag(self, migration_type: str) -> bool:
        with self.postgres_conn.cursor() as cursor:
            cursor.execute(
                "DELETE FROM wiregate_migrations WHERE migration_type = %s",
                (migration_type,),
            )
            return cursor.rowcount > 0

    def list_migration_flags(self) -> List[str]:
        with self.postgres_conn.cursor() as cursor:
            cursor.execute("SELECT migration_type FROM wiregate_migrations")
            return [row[0] for row in cursor.fetchall()]

    def close(self):
        if self.postgres_conn:
            self.postgres_conn.close()
