"""Configuration-scoped database operations.

Extracted from DataBaseManager.py. Re-exported there so existing
``from ...DataBaseManager import ConfigurationDatabase`` keeps working.
"""

import logging

from .validation import validate_table_name
from .singletons import get_redis_manager
from .sqlite_manager import SQLiteDatabaseManager

logger = logging.getLogger('wiregate')


# Configuration-specific database methods (moved from Core.py)
class ConfigurationDatabase:
    """Database methods specific to Configuration class - now async"""
    
    def __init__(self, configuration_name: str):
        self.configuration_name = configuration_name
        self.manager = None  # Will be initialized asynchronously
        self._init_done = False
    
    async def _ensure_initialized(self):
        """Ensure database manager is initialized"""
        if not self._init_done:
            self.manager = await get_redis_manager()
            
            # Ensure global job and log tables exist
            try:
                if isinstance(self.manager, SQLiteDatabaseManager):
                    if not await self.manager.table_exists('PeerJobs'):
                        await self.manager.create_jobs_table()
                    if not await self.manager.table_exists('PeerJobLogs'):
                        await self.manager.create_logs_table()
                else:
                    # PostgreSQL
                    if not self.manager.table_exists('PeerJobs'):
                        self.manager.create_jobs_table()
                    if not self.manager.table_exists('PeerJobLogs'):
                        self.manager.create_logs_table()
            except Exception as e:
                logger.warning(f"Could not create job/log tables: {e}")
            
            self._init_done = True
    
    async def drop_database(self):
        """Drop all tables for this configuration"""
        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_transfer",
            f"{self.configuration_name}_deleted"
        ]
        
        for table in tables:
            if isinstance(self.manager, SQLiteDatabaseManager):
                await self.manager.drop_table(table)
            else:
                self.manager.drop_table(table)
            # Invalidate cache for this table
            self.manager._invalidate_cache(table)
    
    async def create_database(self, db_name=None):
        """Create database tables for this configuration"""
        await self._ensure_initialized()
        if db_name is None:
            db_name = self.configuration_name
        
        # Define table schemas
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
            # AmneziaWG CPS obfuscation parameters
            'I1': 'TEXT',
            'I2': 'TEXT',
            'I3': 'TEXT',
            'I4': 'TEXT',
            'I5': 'TEXT',
            # WgTcpTunnel per-peer setting
            'wgtcptunnel_enabled': 'INTEGER DEFAULT 0'
        }
        
        # Create main table
        if isinstance(self.manager, SQLiteDatabaseManager):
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
        else:
            self.manager.create_table(db_name, main_table_schema)
            self.manager.create_table(f"{db_name}_restrict_access", main_table_schema)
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
            self.manager.create_table(f"{db_name}_transfer", transfer_schema)
            self.manager.create_table(f"{db_name}_deleted", main_table_schema)
    
    async def migrate_database(self):
        """Add missing columns to existing tables and update existing records with default values"""
        await self._ensure_initialized()
        tables = [
            self.configuration_name,
            f"{self.configuration_name}_restrict_access",
            f"{self.configuration_name}_deleted"
        ]
        
        # Define new fields with their default values and SQL types
        new_fields = {
            'traffic': {'default': '[]', 'type': 'TEXT'},
            'address_v4': {'default': None, 'type': 'TEXT'},
            'address_v6': {'default': None, 'type': 'TEXT'},
            'upload_rate_limit': {'default': 0, 'type': 'INTEGER DEFAULT 0'},
            'download_rate_limit': {'default': 0, 'type': 'INTEGER DEFAULT 0'},
            'scheduler_type': {'default': 'htb', 'type': 'TEXT DEFAULT \'htb\''},
            # AmneziaWG CPS obfuscation parameters
            'I1': {'default': '', 'type': 'TEXT'},
            'I2': {'default': '', 'type': 'TEXT'},
            'I3': {'default': '', 'type': 'TEXT'},
            'I4': {'default': '', 'type': 'TEXT'},
            'I5': {'default': '', 'type': 'TEXT'},
            # WgTcpTunnel per-peer setting
            'wgtcptunnel_enabled': {'default': 0, 'type': 'INTEGER DEFAULT 0'}
        }
        
        for table in tables:
            # Validate table name for defense in depth
            try:
                safe_table = validate_table_name(table)
            except ValueError:
                logger.warning(f"Skipping invalid table name during migration: {table}")
                continue
            
            if isinstance(self.manager, SQLiteDatabaseManager):
                table_exists = await self.manager.table_exists(safe_table)
            else:
                table_exists = self.manager.table_exists(safe_table)
            
            if not table_exists:
                logger.debug(f"Table {safe_table} does not exist, skipping migration")
                continue
            
            logger.debug(f"Migrating table {safe_table}...")
            
            try:
                # Get appropriate cursor based on database type
                if isinstance(self.manager, SQLiteDatabaseManager):
                    # SQLite - async operations
                    updated_count = 0
                    
                    # Add missing columns
                    for field, field_info in new_fields.items():
                        try:
                            # Check if column exists by trying to select it
                            try:
                                await self.manager.execute_query(f'SELECT "{field}" FROM "{safe_table}" LIMIT 1')
                            except Exception:
                                # Column doesn't exist, add it
                                await self.manager.conn.execute(f'ALTER TABLE "{safe_table}" ADD COLUMN "{field}" {field_info["type"]}')
                                await self.manager.conn.commit()
                                logger.debug(f"Added column {field} to table {safe_table}")
                        except Exception as e:
                            # Column might already exist, which is fine
                            logger.debug(f"Column {field} might already exist in table {safe_table}: {e}")
                    
                    # Update existing records with default values
                    for field, field_info in new_fields.items():
                        if field_info['default'] is not None:
                            cursor = await self.manager.conn.execute(f'''
                                UPDATE "{safe_table}" 
                                SET "{field}" = ? 
                                WHERE "{field}" IS NULL
                            ''', (field_info['default'],))
                            updated_count += cursor.rowcount
                            await self.manager.conn.commit()
                    
                else:
                    # PostgreSQL - use connection context manager
                    with self.manager.postgres_conn.cursor() as cursor:
                        updated_count = 0
                        
                        # Add missing columns
                        for field, field_info in new_fields.items():
                            try:
                                cursor.execute(f'ALTER TABLE "{safe_table}" ADD COLUMN IF NOT EXISTS "{field}" {field_info["type"]}')
                                logger.debug(f"Added column {field} to table {safe_table}")
                            except Exception as e:
                                logger.warning(f"Could not add column {field} to table {safe_table}: {e}")
                        
                        # Update existing records with default values
                        for field, field_info in new_fields.items():
                            if field_info['default'] is not None:
                                cursor.execute(f'''
                                    UPDATE "{safe_table}" 
                                    SET "{field}" = %s 
                                    WHERE "{field}" IS NULL
                                ''', (field_info['default'],))
                                updated_count += cursor.rowcount
                        
                        # Invalidate cache for this table
                        self.manager._invalidate_cache(safe_table)
                
                logger.debug(f"Migration completed for table {safe_table}: {updated_count} records updated")
                
            except Exception as e:
                logger.error(f"Error migrating table {safe_table}: {e}")
                # Continue with other tables even if one fails
    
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
                if isinstance(self.manager, SQLiteDatabaseManager):
                    sql_statements = await self.manager.dump_table(table)
                else:
                    sql_statements = self.manager.dump_table(table)
                for statement in sql_statements:
                    yield statement
            except Exception as e:
                logger.error(f"Failed to dump table {table}: {e}")
                # Continue with other tables even if one fails
                continue
    
    async def import_database(self, sql_file_path: str) -> bool:
        """Import database from SQL file"""
        await self._ensure_initialized()
        try:
            import os
            if not os.path.exists(sql_file_path):
                return False
            
            # Drop existing tables
            await self.drop_database()
            
            # Create new tables
            await self.create_database()
            await self.migrate_database()
            
            # Read and import SQL statements
            with open(sql_file_path, 'r') as f:
                sql_statements = []
                for line in f.readlines():
                    line = line.rstrip("\n")
                    if len(line) > 0:
                        sql_statements.append(line)
                
                if isinstance(self.manager, SQLiteDatabaseManager):
                    return await self.manager.import_sql_statements(sql_statements)
                else:
                    return self.manager.import_sql_statements(sql_statements)
                
        except Exception as e:
            logger.error(f"Failed to import database: {e}")
            return False
    
    async def get_restricted_peers(self):
        """Get restricted peers"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            return await self.manager.get_all_records(f"{self.configuration_name}_restrict_access")
        else:
            return self.manager.get_all_records(f"{self.configuration_name}_restrict_access")
    
    async def get_peers(self):
        """Get all peers"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            return await self.manager.get_all_records(self.configuration_name)
        else:
            return self.manager.get_all_records(self.configuration_name)
    
    async def search_peer(self, peer_id: str):
        """Search for a specific peer"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            return await self.manager.get_record(self.configuration_name, peer_id)
        else:
            return self.manager.get_record(self.configuration_name, peer_id)
    
    async def insert_peer(self, peer_data: dict):
        """Insert a new peer"""
        await self._ensure_initialized()
        peer_id = peer_data.get('id')
        if peer_id:
            if isinstance(self.manager, SQLiteDatabaseManager):
                result = await self.manager.insert_record(self.configuration_name, peer_id, peer_data)
            else:
                result = self.manager.insert_record(self.configuration_name, peer_id, peer_data)
            # Invalidate cache for this peer
            self.manager._invalidate_cache(self.configuration_name, peer_id)
            return result
        return False
    
    async def update_peer(self, peer_id: str, peer_data: dict):
        """Update a peer"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.update_record(self.configuration_name, peer_id, peer_data)
        else:
            result = self.manager.update_record(self.configuration_name, peer_id, peer_data)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
        return result
    
    async def delete_peer(self, peer_id: str):
        """Delete a peer"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.delete_record(self.configuration_name, peer_id)
        else:
            result = self.manager.delete_record(self.configuration_name, peer_id)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
        return result
    
    async def move_peer_to_restricted(self, peer_id: str):
        """Move peer to restricted access table"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            peer_data = await self.manager.get_record(self.configuration_name, peer_id)
        else:
            peer_data = self.manager.get_record(self.configuration_name, peer_id)
        
        if peer_data:
            # Insert into restricted table
            if isinstance(self.manager, SQLiteDatabaseManager):
                await self.manager.insert_record(f"{self.configuration_name}_restrict_access", peer_id, peer_data)
                await self.manager.delete_record(self.configuration_name, peer_id)
            else:
                self.manager.insert_record(f"{self.configuration_name}_restrict_access", peer_id, peer_data)
                self.manager.delete_record(self.configuration_name, peer_id)
            # Invalidate cache for both tables
            self.manager._invalidate_cache(self.configuration_name, peer_id)
            self.manager._invalidate_cache(f"{self.configuration_name}_restrict_access", peer_id)
            return True
        return False
    
    async def move_peer_from_restricted(self, peer_id: str):
        """Move peer from restricted access table back to main table"""
        await self._ensure_initialized()
        if isinstance(self.manager, SQLiteDatabaseManager):
            peer_data = await self.manager.get_record(f"{self.configuration_name}_restrict_access", peer_id)
        else:
            peer_data = self.manager.get_record(f"{self.configuration_name}_restrict_access", peer_id)
        
        if peer_data:
            # Insert into main table
            if isinstance(self.manager, SQLiteDatabaseManager):
                await self.manager.insert_record(self.configuration_name, peer_id, peer_data)
                await self.manager.delete_record(f"{self.configuration_name}_restrict_access", peer_id)
            else:
                self.manager.insert_record(self.configuration_name, peer_id, peer_data)
                self.manager.delete_record(f"{self.configuration_name}_restrict_access", peer_id)
            # Invalidate cache for both tables
            self.manager._invalidate_cache(self.configuration_name, peer_id)
            self.manager._invalidate_cache(f"{self.configuration_name}_restrict_access", peer_id)
            return True
        return False
    
    async def update_peer_handshake(self, peer_id: str, handshake_time: str, status: str):
        """Update peer handshake information"""
        await self._ensure_initialized()
        updates = {
            'latest_handshake': handshake_time,
            'status': status
        }
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.update_record(self.configuration_name, peer_id, updates)
        else:
            result = self.manager.update_record(self.configuration_name, peer_id, updates)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
        return result
    
    async def update_peer_transfer(self, peer_id: str, total_receive: float, total_sent: float, total_data: float):
        """Update peer transfer data"""
        await self._ensure_initialized()
        updates = {
            'total_receive': total_receive,
            'total_sent': total_sent,
            'total_data': total_data
        }
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.update_record(self.configuration_name, peer_id, updates)
        else:
            result = self.manager.update_record(self.configuration_name, peer_id, updates)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
        return result
    
    async def update_peer_endpoint(self, peer_id: str, endpoint: str):
        """Update peer endpoint"""
        await self._ensure_initialized()
        updates = {'endpoint': endpoint}
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.update_record(self.configuration_name, peer_id, updates)
        else:
            result = self.manager.update_record(self.configuration_name, peer_id, updates)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
        return result
    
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
        
        if isinstance(self.manager, SQLiteDatabaseManager):
            result = await self.manager.update_record(self.configuration_name, peer_id, updates)
        else:
            result = self.manager.update_record(self.configuration_name, peer_id, updates)
        # Invalidate cache for this peer
        self.manager._invalidate_cache(self.configuration_name, peer_id)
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
            
            # Get all records from source table
            if isinstance(self.manager, SQLiteDatabaseManager):
                records = await self.manager.get_all_records(table)
            else:
                records = self.manager.get_all_records(table)
            
            # Insert records into new table
            for record in records:
                record_id = record.get('id')
                if record_id:
                    if isinstance(self.manager, SQLiteDatabaseManager):
                        await self.manager.insert_record(new_table, record_id, record)
                    else:
                        self.manager.insert_record(new_table, record_id, record)
            
            # Invalidate cache for the new table
            self.manager._invalidate_cache(new_table)
        
        return True
    
    async def bulk_insert_peers(self, peers_data: list[dict]):
        """Bulk insert multiple peers into the database"""
        await self._ensure_initialized()
        for peer_data in peers_data:
            peer_id = peer_data.get('id')
            if peer_id:
                if isinstance(self.manager, SQLiteDatabaseManager):
                    await self.manager.insert_record(self.configuration_name, peer_id, peer_data)
                else:
                    self.manager.insert_record(self.configuration_name, peer_id, peer_data)
                # Invalidate cache for this peer
                self.manager._invalidate_cache(self.configuration_name, peer_id)
    
    async def bulk_move_peers_from_restricted(self, peer_ids: list[str]):
        """Bulk move peers from restricted access table back to main table"""
        await self._ensure_initialized()
        for peer_id in peer_ids:
            await self.move_peer_from_restricted(peer_id)
