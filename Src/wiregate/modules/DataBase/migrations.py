"""SQLite → PostgreSQL migration helpers.

Extracted from DataBaseManager.py. ``get_redis_manager_sync`` is imported
lazily inside each function to avoid a circular import at module load time.
"""

import logging
import os
import shutil
import sqlite3

from ..Config import DASHBOARD_TYPE
from .validation import validate_table_name

logger = logging.getLogger('wiregate')


def migrate_sqlite_to_postgres():
    """Migrate any existing SQLite databases to PostgreSQL"""
    from .DataBaseManager import get_redis_manager_sync

    logger.info("Checking for SQLite databases to migrate...")

    try:
        db_manager = get_redis_manager_sync()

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
            db_manager = get_redis_manager_sync()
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
    from .DataBaseManager import get_redis_manager_sync

    try:
        db_manager = get_redis_manager_sync()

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
    from .DataBaseManager import get_redis_manager_sync

    try:
        if DASHBOARD_TYPE.lower() == 'simple':
            logger.info("Simple mode detected, using SQLite database directly")
            return False

        db_manager = get_redis_manager_sync()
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
