"""Configuration-scoped database operations.

Uses the unified async accessor (``get_db()``) — both SQLite and
PostgreSQL backends implement the same async contract, so no isinstance
checks are needed.
"""

import asyncio
import logging

import os

from .Validation import validate_table_name
from .Accessors import get_db
from ..Config.DashboardConfig import DashboardConfig

logger = logging.getLogger('wiregate')


class ConfigurationDatabase:
    """Database methods specific to Configuration class - fully async"""

    def __init__(self, configuration_name: str):
        self.configuration_name = configuration_name
        self.manager = None
        self._init_done = False

    async def _invalidate_cache(self, table_name: str, record_id: str = None) -> None:
        """Invalidate Redis cache entries, awaiting when the backend is async."""
        if not self.manager:
            return
        invalidate = self.manager._invalidate_cache
        if asyncio.iscoroutinefunction(invalidate):
            await invalidate(table_name, record_id)
        else:
            invalidate(table_name, record_id)

    async def _ensure_initialized(self):
        """Ensure database manager is initialized"""
        if not self._init_done:
            self.manager = await get_db()

            # Ensure global job and log tables exist
            try:
                if not await self.manager.table_exists('PeerJobs'):
                    await self.manager.create_jobs_table()
                if not await self.manager.table_exists('PeerJobLogs'):
                    await self.manager.create_logs_table()
            except Exception as e:
                logger.warning(f"Could not create job/log tables: {e}")

            self._init_done = True

    async def drop_database(self):
        """Drop all tables for this configuration in one batched DDL operation."""
        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_transfer",
            f"{self.configuration_name}_deleted",
        ]

        drop_tables = getattr(self.manager, 'drop_tables', None)
        if callable(drop_tables):
            await drop_tables(tables)
        else:
            for table in tables:
                await self.manager.drop_table(table)

        for table in tables:
            await self._invalidate_cache(table)

    async def create_database(self, db_name=None) -> bool:
        """Create database tables for this configuration.

        Returns True when all tables were newly created (fresh schema), False when
        any table already existed and only IF NOT EXISTS creation was applied.
        """
        await self._ensure_initialized()
        if db_name is None:
            db_name = self.configuration_name

        table_names = [
            db_name,
            f"{db_name}_restrict_access",
            f"{db_name}_transfer",
            f"{db_name}_deleted",
        ]
        fresh = True
        for table_name in table_names:
            if await self.manager.table_exists(table_name):
                fresh = False
                break

        main_table_schema = {
            'id': 'VARCHAR PRIMARY KEY',
            'private_key': 'TEXT',
            'DNS': 'TEXT',
            'endpoint_allowed_ip': 'TEXT',
            'name': 'TEXT',
            'total_receive': 'REAL',
            'total_sent': 'REAL',
            'total_data': 'REAL',
            'endpoint': 'TEXT',
            'status': 'TEXT',
            'latest_handshake': 'TEXT',
            'allowed_ip': 'TEXT',
            'cumu_receive': 'REAL',
            'cumu_sent': 'REAL',
            'cumu_data': 'REAL',
            'traffic': 'TEXT',
            'mtu': 'INTEGER',
            'keepalive': 'INTEGER',
            'remote_endpoint': 'TEXT',
            'preshared_key': 'TEXT',
            'address_v4': 'TEXT',
            'address_v6': 'TEXT',
            'upload_rate_limit': 'INTEGER DEFAULT 0',
            'download_rate_limit': 'INTEGER DEFAULT 0',
            'scheduler_type': 'TEXT DEFAULT \'htb\'',
            'I1': 'TEXT',
            'I2': 'TEXT',
            'I3': 'TEXT',
            'I4': 'TEXT',
            'I5': 'TEXT',
            'wgtcptunnel_enabled': 'INTEGER DEFAULT 0'
        }

        await self.manager.create_table(db_name, main_table_schema)
        await self.manager.create_table(f"{db_name}_restrict_access", main_table_schema)
        transfer_schema = {
            'id': 'VARCHAR PRIMARY KEY',
            'total_receive': 'REAL',
            'total_sent': 'REAL',
            'total_data': 'REAL',
            'cumu_receive': 'REAL',
            'cumu_sent': 'REAL',
            'cumu_data': 'REAL',
            'time': 'TIMESTAMP'
        }
        await self.manager.create_table(f"{db_name}_transfer", transfer_schema)
        await self.manager.create_table(f"{db_name}_deleted", main_table_schema)
        return fresh

    async def migrate_database(self, skip_if_fresh: bool = False):
        """Add missing columns to existing tables and update existing records with default values"""
        if skip_if_fresh:
            return

        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_deleted"
        ]

        new_fields = {
            'traffic': {'default': '[]', 'type': 'TEXT'},
            'address_v4': {'default': None, 'type': 'TEXT'},
            'address_v6': {'default': None, 'type': 'TEXT'},
            'upload_rate_limit': {'default': 0, 'type': 'INTEGER DEFAULT 0'},
            'download_rate_limit': {'default': 0, 'type': 'INTEGER DEFAULT 0'},
            'scheduler_type': {'default': 'htb', 'type': 'TEXT DEFAULT \'htb\''},
            'I1': {'default': '', 'type': 'TEXT'},
            'I2': {'default': '', 'type': 'TEXT'},
            'I3': {'default': '', 'type': 'TEXT'},
            'I4': {'default': '', 'type': 'TEXT'},
            'I5': {'default': '', 'type': 'TEXT'},
            'wgtcptunnel_enabled': {'default': 0, 'type': 'INTEGER DEFAULT 0'}
        }

        from .SqliteManager import SQLiteDatabaseManager
        is_sqlite = isinstance(self.manager, SQLiteDatabaseManager)

        for table in tables:
            try:
                safe_table = validate_table_name(table)
            except ValueError:
                logger.warning(f"Skipping invalid table name during migration: {table}")
                continue

            if not await self.manager.table_exists(safe_table):
                logger.debug(f"Table {safe_table} does not exist, skipping migration")
                continue

            logger.debug(f"Migrating table {safe_table}...")

            try:
                updated_count = 0
                schema_changed = False

                for field, field_info in new_fields.items():
                    try:
                        if is_sqlite:
                            try:
                                await self.manager.execute_query(
                                    f'SELECT "{field}" FROM "{safe_table}" LIMIT 1')
                            except Exception:
                                await self.manager.conn.execute(
                                    f'ALTER TABLE "{safe_table}" ADD COLUMN "{field}" {field_info["type"]}')
                                schema_changed = True
                                logger.debug(f"Added column {field} to table {safe_table}")
                        else:
                            await self.manager.execute_query(
                                f'ALTER TABLE "{safe_table}" ADD COLUMN IF NOT EXISTS "{field}" {field_info["type"]}')
                    except Exception as e:
                        logger.debug(f"Column {field} might already exist in table {safe_table}: {e}")

                if is_sqlite and schema_changed:
                    await self.manager.conn.commit()

                for field, field_info in new_fields.items():
                    if field_info['default'] is not None:
                        if is_sqlite:
                            cursor = await self.manager.conn.execute(f'''
                                UPDATE "{safe_table}"
                                SET "{field}" = ?
                                WHERE "{field}" IS NULL
                            ''', (field_info['default'],))
                            updated_count += cursor.rowcount
                        else:
                            await self.manager.execute_query(f'''
                                UPDATE "{safe_table}"
                                SET "{field}" = $1
                                WHERE "{field}" IS NULL
                            ''', (field_info['default'],))

                if is_sqlite and updated_count > 0:
                    await self.manager.conn.commit()

                await self._invalidate_cache(safe_table)
                logger.debug(f"Migration completed for table {safe_table}: {updated_count} records updated")

            except Exception as e:
                logger.error(f"Error migrating table {safe_table}: {e}")

    async def dump_database(self):
        """Dump database data as SQL statements (async generator)"""
        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_transfer",
            f"{self.configuration_name}_deleted"
        ]

        for table in tables:
            try:
                sql_statements = await self.manager.dump_table(table)
                for statement in sql_statements:
                    yield statement
            except Exception as e:
                logger.error(f"Failed to dump table {table}: {e}")
                continue

    async def import_database(self, sql_file_path: str) -> bool:
        """Import database from SQL file"""
        await self._ensure_initialized()
        try:
            wg_base = os.path.realpath(
                DashboardConfig.GetConfig("Server", "wg_conf_path")[1]
            )
            safe_path = os.path.realpath(sql_file_path)
            if safe_path != wg_base and not safe_path.startswith(wg_base + os.sep):
                logger.error("SQL import path outside wg_conf_path: %s", sql_file_path)
                return False
            if not os.path.exists(safe_path):
                return False

            await self.drop_database()
            fresh = await self.create_database()
            if not fresh:
                await self.migrate_database()

            with open(safe_path, 'r') as f:
                sql_statements = []
                for line in f.readlines():
                    line = line.rstrip("\n")
                    if len(line) > 0:
                        sql_statements.append(line)

                return await self.manager.import_sql_statements(sql_statements)

        except Exception as e:
            logger.error(f"Failed to import database: {e}")
            return False

    async def get_restricted_peers(self):
        """Get restricted peers"""
        await self._ensure_initialized()
        return await self.manager.get_all_records(f"{self.configuration_name}_restrict_access")

    async def get_peers(self):
        """Get all peers"""
        await self._ensure_initialized()
        return await self.manager.get_all_records(self.configuration_name)

    async def search_peer(self, peer_id: str):
        """Search for a specific peer"""
        await self._ensure_initialized()
        return await self.manager.get_record(self.configuration_name, peer_id)

    async def insert_peer(self, peer_data: dict):
        """Insert a new peer"""
        await self._ensure_initialized()
        peer_id = peer_data.get('id')
        if peer_id:
            result = await self.manager.insert_record(self.configuration_name, peer_id, peer_data)
            await self._invalidate_cache(self.configuration_name, peer_id)
            return result
        return False

    async def update_peer(self, peer_id: str, peer_data: dict):
        """Update a peer"""
        await self._ensure_initialized()
        result = await self.manager.update_record(self.configuration_name, peer_id, peer_data)
        await self._invalidate_cache(self.configuration_name, peer_id)
        return result

    async def delete_peer(self, peer_id: str):
        """Delete a peer"""
        await self._ensure_initialized()
        result = await self.manager.delete_record(self.configuration_name, peer_id)
        await self._invalidate_cache(self.configuration_name, peer_id)
        return result

    async def move_peer_to_restricted(self, peer_id: str):
        """Move peer to restricted access table"""
        await self._ensure_initialized()
        peer_data = await self.manager.get_record(self.configuration_name, peer_id)

        if peer_data:
            await self.manager.insert_record(f"{self.configuration_name}_restrict_access", peer_id, peer_data)
            await self.manager.delete_record(self.configuration_name, peer_id)
            await self._invalidate_cache(self.configuration_name, peer_id)
            await self._invalidate_cache(f"{self.configuration_name}_restrict_access", peer_id)
            return True
        return False

    async def move_peer_from_restricted(self, peer_id: str):
        """Move peer from restricted access table back to main table"""
        await self._ensure_initialized()
        peer_data = await self.manager.get_record(f"{self.configuration_name}_restrict_access", peer_id)

        if peer_data:
            await self.manager.insert_record(self.configuration_name, peer_id, peer_data)
            await self.manager.delete_record(f"{self.configuration_name}_restrict_access", peer_id)
            await self._invalidate_cache(self.configuration_name, peer_id)
            await self._invalidate_cache(f"{self.configuration_name}_restrict_access", peer_id)
            return True
        return False

    async def update_peer_handshake(self, peer_id: str, handshake_time: str, status: str):
        """Update peer handshake information"""
        await self._ensure_initialized()
        updates = {
            'latest_handshake': handshake_time,
            'status': status
        }
        return await self.manager.update_record(self.configuration_name, peer_id, updates)

    async def update_peer_transfer(self, peer_id: str, total_receive: float, total_sent: float, total_data: float):
        """Update peer transfer data"""
        await self._ensure_initialized()
        updates = {
            'total_receive': total_receive,
            'total_sent': total_sent,
            'total_data': total_data
        }
        return await self.manager.update_record(self.configuration_name, peer_id, updates)

    async def update_peer_endpoint(self, peer_id: str, endpoint: str):
        """Update peer endpoint"""
        await self._ensure_initialized()
        updates = {'endpoint': endpoint}
        return await self.manager.update_record(self.configuration_name, peer_id, updates)

    async def reset_peer_data_usage(self, peer_id: str, reset_type: str):
        """Reset peer data usage"""
        await self._ensure_initialized()
        if reset_type == "total":
            updates = {
                'total_data': 0,
                'cumu_data': 0,
                'total_receive': 0,
                'cumu_receive': 0,
                'total_sent': 0,
                'cumu_sent': 0
            }
        elif reset_type == "receive":
            updates = {
                'total_receive': 0,
                'cumu_receive': 0
            }
        elif reset_type == "sent":
            updates = {
                'total_sent': 0,
                'cumu_sent': 0
            }
        else:
            return False

        result = await self.manager.update_record(self.configuration_name, peer_id, updates)
        await self._invalidate_cache(self.configuration_name, peer_id)
        return result

    async def copy_database_to(self, new_configuration_name: str):
        """Copy database to new configuration name"""
        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_deleted",
            f"{self.configuration_name}_transfer"
        ]

        for table in tables:
            new_table = table.replace(self.configuration_name, new_configuration_name)
            records = await self.manager.get_all_records(table)

            for record in records:
                record_id = record.get('id')
                if record_id:
                    await self.manager.insert_record(new_table, record_id, record)

            await self._invalidate_cache(new_table)

        return True

    async def batch_update_peer_stats(self, peer_updates: dict[str, dict]):
        """Batch-update peer stats with a single table-cache invalidation."""
        await self._ensure_initialized()
        if not peer_updates:
            return True

        updates = list(peer_updates.items())
        batch_fn = getattr(self.manager, 'update_records_batch', None)
        if callable(batch_fn):
            await batch_fn(self.configuration_name, updates, invalidate_cache=False)
        else:
            for peer_id, data in updates:
                await self.manager.update_record(self.configuration_name, peer_id, data)

        await self._invalidate_cache(self.configuration_name)
        return True

    async def bulk_insert_peers(self, peers_data: list[dict]):
        """Bulk insert multiple peers into the database"""
        await self._ensure_initialized()
        records = []
        for peer_data in peers_data:
            peer_id = peer_data.get('id')
            if peer_id:
                records.append((peer_id, peer_data))

        if not records:
            return True

        bulk_fn = getattr(self.manager, 'bulk_insert_records', None)
        if callable(bulk_fn):
            await bulk_fn(self.configuration_name, records, invalidate_cache=False)
        else:
            for peer_id, peer_data in records:
                await self.manager.insert_record(self.configuration_name, peer_id, peer_data)

        await self._invalidate_cache(self.configuration_name)
        return True

    async def bulk_move_peers_from_restricted(self, peer_ids: list[str]):
        """Bulk move peers from restricted access table back to main table"""
        await self._ensure_initialized()
        for peer_id in peer_ids:
            await self.move_peer_from_restricted(peer_id)
