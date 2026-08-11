"""Async SQLite database manager for simple deployments.

Extracted from DataBaseManager.py. Re-exported there so existing
``from ...DataBaseManager import SQLiteDatabaseManager`` keeps working.
"""

import asyncio
import json
import logging
import os
from typing import Any, Callable, Dict, List, Optional, TypeVar

import aiosqlite

from ..Config import DB_PATH
from .Validation import DatabaseError, validate_table_name, validate_column_name, db_serialize_data, db_deserialize_data

logger = logging.getLogger('wiregate')

# SQLite allows one schema writer; parallel deleteConfiguration drops four tables
# each — serialize DDL and wait/retry on transient lock contention.
_ddl_lock = asyncio.Lock()
_SQLITE_BUSY_RETRIES = 6
_SQLITE_BUSY_BASE_DELAY = 0.05

_T = TypeVar('_T')


async def _apply_sqlite_pragmas(conn: aiosqlite.Connection) -> None:
    """Per-connection pragmas; journal_mode=WAL persists on the database file."""
    await conn.execute('PRAGMA journal_mode=WAL')
    await conn.execute('PRAGMA busy_timeout=30000')
    await conn.execute('PRAGMA synchronous=NORMAL')
    await conn.execute('PRAGMA foreign_keys=ON')


def _is_sqlite_locked(exc: BaseException) -> bool:
    msg = str(exc).lower()
    return 'locked' in msg or 'busy' in msg


async def _retry_on_locked(operation: Callable[[], Any]) -> _T:
    """Retry an async DB operation when SQLite reports a transient lock."""
    delay = _SQLITE_BUSY_BASE_DELAY
    last_exc: Optional[BaseException] = None
    for attempt in range(_SQLITE_BUSY_RETRIES):
        try:
            return await operation()
        except aiosqlite.Error as exc:
            if not _is_sqlite_locked(exc):
                raise
            last_exc = exc
            if attempt + 1 >= _SQLITE_BUSY_RETRIES:
                break
            await asyncio.sleep(delay)
            delay = min(delay * 2, 1.0)
    if last_exc is not None:
        raise last_exc
    raise RuntimeError('retry_on_locked called without executing operation')


class SQLiteDatabaseManager:
    """
    Async SQLite database manager for simple deployments
    Uses aiosqlite for thread-safe async operations

    All methods are async to ensure thread-safe access when used from async contexts.
    See Docs/ARCHITECTURE.md for database architecture documentation.
    """

    dialect = 'sqlite'

    def __init__(self, db_path=None):
        """Initialize SQLite connection (async initialization required)"""
        if db_path is None:
            db_path = os.path.join(DB_PATH, 'wgdashboard.db')
        
        # Ensure directory exists
        os.makedirs(os.path.dirname(db_path), exist_ok=True)
        
        self.db_path = db_path
        self.conn = None
        self._init_event = None
        # Note: Connection will be initialized asynchronously via _init_sqlite()
        
    async def _init_sqlite(self):
        """Initialize async SQLite connection"""
        try:
            self.conn = await aiosqlite.connect(self.db_path)
            self.conn.row_factory = aiosqlite.Row  # Enable dict-like access
            await _apply_sqlite_pragmas(self.conn)
            logger.info(f"Successfully connected to async SQLite database: {self.db_path}")
        except Exception as e:
            logger.error(f"Failed to connect to async SQLite database: {e}")
            raise
    
    def _ensure_initialized(self):
        """Ensure database connection is initialized (for sync compatibility)"""
        if self.conn is None:
            # Try to initialize synchronously if not already done
            if self._init_event is None:
                self._init_event = asyncio.Event()
                try:
                    # Try to get running event loop
                    loop = asyncio.get_event_loop()
                    if loop.is_running():
                        # If loop is running, we need to wait for async init
                        # This is a fallback - ideally all code should use async methods
                        logger.warning("SQLiteDatabaseManager used synchronously - connection may not be initialized")
                    else:
                        # No running loop, can initialize directly
                        loop.run_until_complete(self._init_sqlite())
                except RuntimeError:
                    # No event loop, create one
                    asyncio.run(self._init_sqlite())
    
    @property
    def redis_client(self):
        """Mock Redis client for compatibility - returns None in simple mode"""
        return None
    
    def _serialize_data_for_db(self, data: Dict[str, Any]) -> Dict[str, Any]:
        """Serialize data for database storage (convert lists to JSON strings)."""
        return db_serialize_data(data)
    
    def _deserialize_data_from_db(self, data: Dict[str, Any]) -> Dict[str, Any]:
        """Deserialize data from database (convert JSON strings back to lists)."""
        return db_deserialize_data(data)
    
    async def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        """Create a table with the given schema"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            columns = []
            for column_name, column_type in schema.items():
                columns.append(f"{column_name} {column_type}")
            
            create_sql = f'CREATE TABLE IF NOT EXISTS "{safe_table_name}" ({", ".join(columns)})'

            async def _create() -> None:
                async with _ddl_lock:
                    await self.conn.execute(create_sql)
                    await self.conn.commit()

            await _retry_on_locked(_create)
            logger.debug(f"Created table {safe_table_name}")
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to create table {table_name}: {e}")
            raise DatabaseError(f"Failed to create table: {e}")
    
    async def insert_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Insert a record into the table.

        key_column is the primary-key column the record_id maps to (defaults to
        "id"); tables keyed by another column (e.g. the CPS metrics table keyed
        by pattern_hash) pass it explicitly so we don't inject a non-existent
        "id" column.
        """
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            validate_column_name(key_column)
            
            # Ensure the record_id is present under its key column
            data[key_column] = record_id
            
            # Serialize data for database storage
            serialized_data = self._serialize_data_for_db(data)
            
            columns = list(serialized_data.keys())
            placeholders = ['?' for _ in columns]
            values = list(serialized_data.values())
            
            insert_sql = f'INSERT INTO "{safe_table_name}" ({", ".join(columns)}) VALUES ({", ".join(placeholders)})'

            async def _insert() -> None:
                await self.conn.execute(insert_sql, values)
                await self.conn.commit()

            await _retry_on_locked(_insert)
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to insert record into {table_name}: {e}")
            raise DatabaseError(f"Failed to insert record: {e}")
    
    async def update_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Update a record in the table.

        key_column selects the WHERE-clause key (defaults to "id"); tables keyed
        by another column (e.g. the CPS metrics table keyed by pattern_hash)
        pass it explicitly.
        """
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            # Serialize data for database storage
            serialized_data = self._serialize_data_for_db(data)
            
            set_clauses = [f"{key} = ?" for key in serialized_data.keys()]
            values = list(serialized_data.values()) + [record_id]
            
            update_sql = f'UPDATE "{safe_table_name}" SET {", ".join(set_clauses)} WHERE "{safe_key_column}" = ?'

            rowcount = 0

            async def _update() -> None:
                nonlocal rowcount
                cursor = await self.conn.execute(update_sql, values)
                rowcount = cursor.rowcount
                await self.conn.commit()

            await _retry_on_locked(_update)
            return rowcount > 0
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to update record in {table_name}: {e}")
            raise DatabaseError(f"Failed to update record: {e}")

    async def update_records_batch(
        self,
        table_name: str,
        updates: List[tuple[str, Dict[str, Any]]],
        key_column: str = "id",
        invalidate_cache: bool = True,
    ) -> bool:
        """Update many records in one transaction (SQLite has no Redis cache)."""
        if not updates:
            return True
        try:
            if self.conn is None:
                await self._init_sqlite()

            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            async def _batch_update() -> None:
                for record_id, data in updates:
                    serialized_data = self._serialize_data_for_db(data)
                    set_clauses = [f"{key} = ?" for key in serialized_data.keys()]
                    values = list(serialized_data.values()) + [record_id]
                    update_sql = (
                        f'UPDATE "{safe_table_name}" SET {", ".join(set_clauses)} '
                        f'WHERE "{safe_key_column}" = ?'
                    )
                    await self.conn.execute(update_sql, values)
                await self.conn.commit()

            await _retry_on_locked(_batch_update)
            if invalidate_cache:
                self._invalidate_cache(safe_table_name)
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to batch update records in {table_name}: {e}")
            raise DatabaseError(f"Failed to batch update records: {e}")

    async def bulk_insert_records(
        self,
        table_name: str,
        records: List[tuple[str, Dict[str, Any]]],
        key_column: str = "id",
        invalidate_cache: bool = True,
    ) -> bool:
        """Insert many records in one transaction."""
        if not records:
            return True
        try:
            if self.conn is None:
                await self._init_sqlite()

            safe_table_name = validate_table_name(table_name)
            validate_column_name(key_column)

            first_record = dict(records[0][1])
            first_record[key_column] = records[0][0]
            serialized_first = self._serialize_data_for_db(first_record)
            columns = list(serialized_first.keys())
            placeholders = ['?' for _ in columns]
            insert_sql = (
                f'INSERT INTO "{safe_table_name}" ({", ".join(columns)}) '
                f'VALUES ({", ".join(placeholders)})'
            )

            async def _batch_insert() -> None:
                rows = []
                for record_id, data in records:
                    record_data = dict(data)
                    record_data[key_column] = record_id
                    serialized_data = self._serialize_data_for_db(record_data)
                    rows.append([serialized_data[col] for col in columns])
                await self.conn.executemany(insert_sql, rows)
                await self.conn.commit()

            await _retry_on_locked(_batch_insert)
            if invalidate_cache:
                self._invalidate_cache(safe_table_name)
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to bulk insert records into {table_name}: {e}")
            raise DatabaseError(f"Failed to bulk insert records: {e}")
    
    async def get_record(self, table_name: str, record_id: str, key_column: str = "id") -> Optional[Dict[str, Any]]:
        """Get a single record by its key column (defaults to "id")."""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            select_sql = f'SELECT * FROM "{safe_table_name}" WHERE "{safe_key_column}" = ?'
            cursor = await self.conn.execute(select_sql, (record_id,))
            row = await cursor.fetchone()
            
            if row:
                data = dict(row)
                return self._deserialize_data_from_db(data)
            return None
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get record from {table_name}: {e}")
            raise DatabaseError(f"Failed to get record: {e}")
    
    async def get_all_records(self, table_name: str) -> List[Dict[str, Any]]:
        """Get all records from a table"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            select_sql = f'SELECT * FROM "{safe_table_name}"'
            cursor = await self.conn.execute(select_sql)
            rows = await cursor.fetchall()
            
            return [self._deserialize_data_from_db(dict(row)) for row in rows]
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get records from {table_name}: {e}")
            raise DatabaseError(f"Failed to get records: {e}")
    
    async def delete_record(self, table_name: str, record_id: str, key_column: str = "id") -> bool:
        """Delete a record by its key column (defaults to "id")."""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            delete_sql = f'DELETE FROM "{safe_table_name}" WHERE "{safe_key_column}" = ?'

            rowcount = 0

            async def _delete() -> None:
                nonlocal rowcount
                cursor = await self.conn.execute(delete_sql, (record_id,))
                rowcount = cursor.rowcount
                await self.conn.commit()

            await _retry_on_locked(_delete)
            return rowcount > 0
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to delete record from {table_name}: {e}")
            raise DatabaseError(f"Failed to delete record: {e}")
    
    async def drop_table(self, table_name: str) -> bool:
        """Drop a table"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            drop_sql = f'DROP TABLE IF EXISTS "{safe_table_name}"'

            async def _drop() -> None:
                async with _ddl_lock:
                    await self.conn.execute(drop_sql)
                    await self.conn.commit()

            await _retry_on_locked(_drop)
            logger.debug(f"Dropped table {table_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to drop table {table_name}: {e}")
            return False

    async def drop_tables(self, table_names: List[str]) -> bool:
        """Drop multiple tables under one DDL lock (SQLite schema writer)."""
        if not table_names:
            return True
        try:
            if self.conn is None:
                await self._init_sqlite()

            safe_names = [validate_table_name(name) for name in table_names]
            drop_sql = ', '.join(f'"{name}"' for name in safe_names)
            drop_sql = f'DROP TABLE IF EXISTS {drop_sql}'

            async def _drop() -> None:
                async with _ddl_lock:
                    await self.conn.execute(drop_sql)
                    await self.conn.commit()

            await _retry_on_locked(_drop)
            logger.debug(f"Dropped tables: {', '.join(table_names)}")
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to drop tables {table_names}: {e}")
            return False
    
    async def table_exists(self, table_name: str) -> bool:
        """Check if table exists in SQLite"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            if self.conn is None:
                await self._init_sqlite()
            
            cursor = await self.conn.execute("""
                SELECT name FROM sqlite_master 
                WHERE type='table' AND name=?
            """, (safe_table_name,))
            result = await cursor.fetchone()
            return result is not None
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to check if table {table_name} exists: {e}")
            raise DatabaseError(f"Failed to check table existence: {e}")
    
    async def get_all_keys(self) -> List[str]:
        """Get all table names from SQLite"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            cursor = await self.conn.execute("""
                SELECT name FROM sqlite_master 
                WHERE type='table' AND name LIKE 'wiregate_%'
            """)
            rows = await cursor.fetchall()
            tables = [row[0] for row in rows]
            return tables
        except Exception as e:
            logger.error(f"Failed to get table names: {e}")
            return []
    
    def _invalidate_cache(self, table_name: str, record_id: str = None) -> bool:
        """No-op cache invalidation for SQLite (no cache)"""
        # SQLite doesn't use Redis cache, so this is a no-op
        return True
    
    async def dump_table(self, table_name: str) -> List[str]:
        """Dump table data as SQL INSERT statements (for compatibility)"""
        try:
            records = await self.get_all_records(table_name)
            sql_statements = []
            
            for record in records:
                # Convert record to SQL INSERT statement
                columns = list(record.keys())
                values = []
                for col in columns:
                    if record[col] is None:
                        values.append('NULL')
                    elif isinstance(record[col], str):
                        # Escape single quotes in strings
                        escaped_value = record[col].replace("'", "''")
                        values.append(f"'{escaped_value}'")
                    else:
                        values.append(f"'{record[col]}'")
                
                columns_quoted = ", ".join([f"\"{col}\"" for col in columns])
                values_joined = ", ".join(values)
                sql = f"INSERT INTO \"{table_name}\" ({columns_quoted}) VALUES ({values_joined});"
                sql_statements.append(sql)
            
            return sql_statements
        except Exception as e:
            logger.error(f"Failed to dump table {table_name}: {e}")
            return []
    
    async def import_sql_statements(self, sql_statements: List[str]) -> bool:
        """Import SQL statements into SQLite"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            for sql in sql_statements:
                if sql.strip().startswith('INSERT INTO'):
                    try:
                        await self.conn.execute(sql)
                    except Exception as e:
                        logger.warning(f"Failed to execute SQL statement: {sql[:100]}... Error: {e}")
                        continue
            
            await self.conn.commit()
            logger.debug(f"Imported {len(sql_statements)} SQL statements")
            return True
        except Exception as e:
            logger.error(f"Failed to import SQL statements: {e}")
            return False
    
    async def create_jobs_table(self) -> bool:
        """Create jobs table in SQLite"""
        try:
            schema = {
                'id': 'VARCHAR PRIMARY KEY',
                'JobID': 'VARCHAR UNIQUE NOT NULL',
                'Configuration': 'TEXT NOT NULL',
                'Peer': 'TEXT NOT NULL',
                'Field': 'TEXT',
                'Operator': 'TEXT',
                'Value': 'TEXT',
                'CreationDate': 'TIMESTAMP',
                'ExpireDate': 'TIMESTAMP',
                'Action': 'TEXT',
                'created_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            return await self.create_table('PeerJobs', schema)
        except Exception as e:
            logger.error(f"Failed to create jobs table: {e}")
            return False
    
    async def create_logs_table(self) -> bool:
        """Create logs table in SQLite"""
        try:
            schema = {
                'id': 'VARCHAR PRIMARY KEY',
                'LogID': 'VARCHAR UNIQUE NOT NULL',
                'JobID': 'VARCHAR NOT NULL',
                'LogDate': 'TIMESTAMP',
                'Status': 'BOOLEAN',
                'Message': 'TEXT',
                'created_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            return await self.create_table('PeerJobLogs', schema)
        except Exception as e:
            logger.error(f"Failed to create logs table: {e}")
            return False
    
    async def _ensure_brute_force_table(self) -> bool:
        """Ensure brute_force_attempts table exists"""
        try:
            schema = {
                'identifier': 'VARCHAR PRIMARY KEY',
                'attempts': 'INTEGER DEFAULT 0',
                'locked_until': 'TIMESTAMP',
                'last_attempt': 'TIMESTAMP',
                'updated_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            return await self.create_table('brute_force_attempts', schema)
        except Exception as e:
            logger.error(f"Failed to create brute force table: {e}")
            return False
    
    async def get_brute_force_attempts(self, identifier: str) -> Dict[str, Any]:
        """Get brute force attempts for an identifier from SQLite"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_brute_force_table()
            cursor = await self.conn.execute("""
                SELECT attempts, locked_until, last_attempt 
                FROM brute_force_attempts 
                WHERE identifier = ?
            """, (identifier,))
            result = await cursor.fetchone()
            
            if result:
                return {
                    'attempts': result['attempts'],
                    'locked_until': result['locked_until'],
                    'last_attempt': result['last_attempt']
                }
            return {'attempts': 0, 'locked_until': None, 'last_attempt': None}
        except Exception as e:
            logger.error(f"Failed to get brute force attempts: {e}")
            return {'attempts': 0, 'locked_until': None, 'last_attempt': None}
    
    async def record_brute_force_attempt(self, identifier: str, max_attempts: int, lockout_time: int) -> bool:
        """Record a brute force attempt in SQLite"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_brute_force_table()
            
            # Check if record exists
            cursor = await self.conn.execute("SELECT attempts FROM brute_force_attempts WHERE identifier = ?", (identifier,))
            result = await cursor.fetchone()
            
            if result:
                # Update existing record
                attempts = result[0] + 1
                await self.conn.execute("""
                    UPDATE brute_force_attempts 
                    SET attempts = ?, last_attempt = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP
                    WHERE identifier = ?
                """, (attempts, identifier))
            else:
                # Insert new record
                attempts = 1
                await self.conn.execute("""
                    INSERT INTO brute_force_attempts (identifier, attempts, last_attempt)
                    VALUES (?, ?, CURRENT_TIMESTAMP)
                """, (identifier, attempts))
            
            # If max attempts reached, set lockout
            if attempts >= max_attempts:
                await self.conn.execute("""
                    UPDATE brute_force_attempts 
                    SET locked_until = datetime('now', '+' || ? || ' seconds')
                    WHERE identifier = ?
                """, (lockout_time, identifier))
            
            await self.conn.commit()
            return True
        except Exception as e:
            logger.error(f"Failed to record brute force attempt: {e}")
            return False
    
    async def clear_brute_force_attempts(self, identifier: str) -> bool:
        """Clear brute force attempts for successful authentication"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_brute_force_table()
            await self.conn.execute("DELETE FROM brute_force_attempts WHERE identifier = ?", (identifier,))
            await self.conn.commit()
            return True
        except Exception as e:
            logger.error(f"Failed to clear brute force attempts: {e}")
            return False
    
    async def cleanup_expired_brute_force(self) -> int:
        """Clean up expired brute force records"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_brute_force_table()
            cursor = await self.conn.execute("""
                DELETE FROM brute_force_attempts 
                WHERE locked_until IS NOT NULL AND locked_until < CURRENT_TIMESTAMP
            """)
            await self.conn.commit()
            return cursor.rowcount
        except Exception as e:
            logger.error(f"Failed to cleanup expired brute force records: {e}")
            return 0
    
    async def execute_query(self, query: str, params: tuple = None) -> List[Dict[str, Any]]:
        """Execute a custom query.

        Supports ``%s`` placeholders (psycopg2-style) which are automatically
        converted to ``?`` for SQLite compatibility.
        """
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            # Convert %s placeholders to ? for SQLite
            sql = query.replace('%s', '?') if params else query
            cursor = await self.conn.execute(sql, params or ())
            rows = await cursor.fetchall()
            return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to execute query: {e}")
            return []
    
    # =========================================================================
    # TLS Pipe Routes Table Methods (for shared TLS pipe server persistence)
    # =========================================================================
    
    async def _ensure_tlspipe_routes_table(self) -> bool:
        """Ensure tlspipe_routes table exists for shared TLS pipe persistence"""
        try:
            schema = {
                'config_name': 'VARCHAR PRIMARY KEY',
                'password_encrypted': 'TEXT NOT NULL',
                'wireguard_port': 'INTEGER NOT NULL',
                'tls_server_name': 'TEXT',
                'enabled': 'INTEGER DEFAULT 1',
                'created_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP',
                'updated_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            return await self.create_table('tlspipe_routes', schema)
        except Exception as e:
            logger.error(f"Failed to create tlspipe_routes table: {e}")
            return False
    
    async def save_tlspipe_route(self, config_name: str, password_encrypted: str, 
                                  wireguard_port: int, tls_server_name: str = None) -> bool:
        """Save or update a TLS pipe route"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_tlspipe_routes_table()
            
            # Upsert: insert or replace
            await self.conn.execute("""
                INSERT OR REPLACE INTO tlspipe_routes 
                (config_name, password_encrypted, wireguard_port, tls_server_name, enabled, updated_at)
                VALUES (?, ?, ?, ?, 1, CURRENT_TIMESTAMP)
            """, (config_name, password_encrypted, wireguard_port, tls_server_name))
            await self.conn.commit()
            logger.debug(f"Saved TLS pipe route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to save TLS pipe route: {e}")
            return False
    
    async def get_tlspipe_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a TLS pipe route by config name"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_tlspipe_routes_table()
            cursor = await self.conn.execute("""
                SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
                FROM tlspipe_routes WHERE config_name = ?
            """, (config_name,))
            result = await cursor.fetchone()
            
            if result:
                return dict(result)
            return None
        except Exception as e:
            logger.error(f"Failed to get TLS pipe route: {e}")
            return None
    
    async def get_all_tlspipe_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled TLS pipe routes"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_tlspipe_routes_table()
            cursor = await self.conn.execute("""
                SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
                FROM tlspipe_routes WHERE enabled = 1
            """)
            rows = await cursor.fetchall()
            return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all TLS pipe routes: {e}")
            return []
    
    async def delete_tlspipe_route(self, config_name: str) -> bool:
        """Delete a TLS pipe route"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_tlspipe_routes_table()
            await self.conn.execute("DELETE FROM tlspipe_routes WHERE config_name = ?", (config_name,))
            await self.conn.commit()
            logger.debug(f"Deleted TLS pipe route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to delete TLS pipe route: {e}")
            return False
    
    # =========================================================================
    # WgTcpTunnel Routes Table Methods (for wg-tcp-tunnel server persistence)
    # =========================================================================
    
    async def _ensure_wgtcptunnel_routes_table(self) -> bool:
        """Ensure wgtcptunnel_routes table exists for TCP tunnel persistence"""
        try:
            schema = {
                'config_name': 'VARCHAR PRIMARY KEY',
                'tcp_port': 'INTEGER NOT NULL',
                'wireguard_port': 'INTEGER NOT NULL',
                'use_websocket': 'INTEGER DEFAULT 0',
                'max_connections': 'INTEGER',
                'max_queue_size': 'INTEGER',
                'use_tls': 'INTEGER DEFAULT 0',
                'tls_cert_path': 'VARCHAR',
                'tls_key_path': 'VARCHAR',
                'tls_ca_path': 'VARCHAR',
                'bind_address': "VARCHAR DEFAULT '0.0.0.0'",
                'enabled': 'INTEGER DEFAULT 1',
                'created_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP',
                'updated_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            result = await self.create_table('wgtcptunnel_routes', schema)
            
            # Add TLS columns if they don't exist (migration for existing tables)
            if self.conn:
                try:
                    await self.conn.execute("ALTER TABLE wgtcptunnel_routes ADD COLUMN use_tls INTEGER DEFAULT 0")
                except:
                    pass  # Column already exists
                try:
                    await self.conn.execute("ALTER TABLE wgtcptunnel_routes ADD COLUMN tls_cert_path VARCHAR")
                except:
                    pass
                try:
                    await self.conn.execute("ALTER TABLE wgtcptunnel_routes ADD COLUMN tls_key_path VARCHAR")
                except:
                    pass
                try:
                    await self.conn.execute("ALTER TABLE wgtcptunnel_routes ADD COLUMN tls_ca_path VARCHAR")
                except:
                    pass
                try:
                    await self.conn.execute("ALTER TABLE wgtcptunnel_routes ADD COLUMN bind_address VARCHAR DEFAULT '0.0.0.0'")
                except:
                    pass
                await self.conn.commit()
            
            return result
        except Exception as e:
            logger.error(f"Failed to create wgtcptunnel_routes table: {e}")
            return False
    
    async def save_wgtcptunnel_route(self, config_name: str, tcp_port: int, 
                                      wireguard_port: int, use_websocket: bool = False,
                                      max_connections: int = None, max_queue_size: int = None,
                                      use_tls: bool = False, tls_cert_path: str = None,
                                      tls_key_path: str = None, tls_ca_path: str = None,
                                      thread_count: int = None, cpu_affinity: str = None,
                                      bind_address: str = "0.0.0.0") -> bool:
        """Save or update a wg-tcp-tunnel route"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_wgtcptunnel_routes_table()
            
            # Upsert: insert or replace
            await self.conn.execute("""
                INSERT OR REPLACE INTO wgtcptunnel_routes 
                (config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size, 
                 use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, CURRENT_TIMESTAMP)
            """, (config_name, tcp_port, wireguard_port, 1 if use_websocket else 0, max_connections, max_queue_size,
                  1 if use_tls else 0, tls_cert_path, tls_key_path, tls_ca_path, bind_address))
            await self.conn.commit()
            logger.debug(f"Saved wg-tcp-tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to save wg-tcp-tunnel route: {e}")
            return False
    
    async def get_wgtcptunnel_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a wg-tcp-tunnel route by config name"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_wgtcptunnel_routes_table()
            cursor = await self.conn.execute("""
                SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
                       use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled
                FROM wgtcptunnel_routes WHERE config_name = ?
            """, (config_name,))
            result = await cursor.fetchone()
            
            if result:
                return dict(result)
            return None
        except Exception as e:
            logger.error(f"Failed to get wg-tcp-tunnel route: {e}")
            return None
    
    async def get_all_wgtcptunnel_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled wg-tcp-tunnel routes"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_wgtcptunnel_routes_table()
            cursor = await self.conn.execute("""
                SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
                       use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled
                FROM wgtcptunnel_routes WHERE enabled = 1
            """)
            rows = await cursor.fetchall()
            return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all wg-tcp-tunnel routes: {e}")
            return []

    
    async def delete_wgtcptunnel_route(self, config_name: str) -> bool:
        """Delete a wg-tcp-tunnel route"""
        try:
            if self.conn is None:
                await self._init_sqlite()
            
            await self._ensure_wgtcptunnel_routes_table()
            await self.conn.execute("DELETE FROM wgtcptunnel_routes WHERE config_name = ?", (config_name,))
            await self.conn.commit()
            logger.debug(f"Deleted wg-tcp-tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to delete wg-tcp-tunnel route: {e}")
            return False

    # =========================================================================
    # Cloudflare Tunnel Routes Table Methods
    # =========================================================================

    async def _ensure_cloudflare_tunnels_table(self) -> bool:
        """Ensure cloudflare_tunnels table exists for Cloudflare tunnel persistence"""
        try:
            schema = {
                'config_name': 'VARCHAR PRIMARY KEY',
                'tunnel_id': 'VARCHAR',
                'tunnel_name': 'VARCHAR',
                'zone': 'VARCHAR',
                'hostname': 'VARCHAR NOT NULL',
                'service_port': 'INTEGER NOT NULL',
                'token_enc': 'TEXT',
                'managed': "VARCHAR DEFAULT 'api'",
                'service_token_id': 'VARCHAR',
                'status': "VARCHAR DEFAULT 'pending'",
                'enabled': 'INTEGER DEFAULT 1',
                'created_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP',
                'updated_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP',
            }
            result = await self.create_table('cloudflare_tunnels', schema)

            # Add columns if they don't exist (migration for existing tables)
            if self.conn:
                migrations = [
                    ('tunnel_id', 'VARCHAR'),
                    ('tunnel_name', 'VARCHAR'),
                    ('zone', 'VARCHAR'),
                    ('token_enc', 'TEXT'),
                    ("managed", "VARCHAR DEFAULT 'api'"),
                    ('service_token_id', 'VARCHAR'),
                    ("status", "VARCHAR DEFAULT 'pending'"),
                ]
                for column, col_type in migrations:
                    try:
                        await self.conn.execute(f"ALTER TABLE cloudflare_tunnels ADD COLUMN {column} {col_type}")
                    except Exception:
                        pass  # Column already exists
                await self.conn.commit()

            return result
        except Exception as e:
            logger.error(f"Failed to create cloudflare_tunnels table: {e}")
            return False

    async def save_cloudflare_tunnel(self, config_name: str, tunnel_id: str = None,
                                     tunnel_name: str = None, zone: str = None,
                                     hostname: str = None, service_port: int = None,
                                     token_enc: str = None, managed: str = 'api',
                                     service_token_id: str = None,
                                     status: str = 'pending') -> bool:
        """Save or update a Cloudflare tunnel route"""
        try:
            if self.conn is None:
                await self._init_sqlite()

            await self._ensure_cloudflare_tunnels_table()

            # Upsert: insert or replace
            await self.conn.execute("""
                INSERT OR REPLACE INTO cloudflare_tunnels
                (config_name, tunnel_id, tunnel_name, zone, hostname, service_port, token_enc,
                 managed, service_token_id, status, enabled, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, CURRENT_TIMESTAMP)
            """, (config_name, tunnel_id, tunnel_name, zone, hostname, service_port, token_enc,
                  managed, service_token_id, status))
            await self.conn.commit()
            logger.debug(f"Saved Cloudflare tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to save Cloudflare tunnel route: {e}")
            return False

    async def get_cloudflare_tunnel(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a Cloudflare tunnel route by config name"""
        try:
            if self.conn is None:
                await self._init_sqlite()

            await self._ensure_cloudflare_tunnels_table()
            cursor = await self.conn.execute("""
                SELECT config_name, tunnel_id, tunnel_name, zone, hostname, service_port,
                       token_enc, managed, service_token_id, status, enabled
                FROM cloudflare_tunnels WHERE config_name = ?
            """, (config_name,))
            result = await cursor.fetchone()

            if result:
                return dict(result)
            return None
        except Exception as e:
            logger.error(f"Failed to get Cloudflare tunnel route: {e}")
            return None

    async def get_all_cloudflare_tunnels(self) -> List[Dict[str, Any]]:
        """Get all enabled Cloudflare tunnel routes"""
        try:
            if self.conn is None:
                await self._init_sqlite()

            await self._ensure_cloudflare_tunnels_table()
            cursor = await self.conn.execute("""
                SELECT config_name, tunnel_id, tunnel_name, zone, hostname, service_port,
                       token_enc, managed, service_token_id, status, enabled
                FROM cloudflare_tunnels WHERE enabled = 1
            """)
            rows = await cursor.fetchall()
            return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all Cloudflare tunnel routes: {e}")
            return []

    async def delete_cloudflare_tunnel(self, config_name: str) -> bool:
        """Delete a Cloudflare tunnel route"""
        try:
            if self.conn is None:
                await self._init_sqlite()

            await self._ensure_cloudflare_tunnels_table()
            await self.conn.execute("DELETE FROM cloudflare_tunnels WHERE config_name = ?", (config_name,))
            await self.conn.commit()
            logger.debug(f"Deleted Cloudflare tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to delete Cloudflare tunnel route: {e}")
            return False
    
    async def close(self):
        """Close the database connection"""
        if self.conn:
            await self.conn.close()
            logger.info("Async SQLite database connection closed")

    async def close_connections(self):
        """Alias for ``close()`` — matches the interface of ``AsyncDatabaseManager``."""
        await self.close()

