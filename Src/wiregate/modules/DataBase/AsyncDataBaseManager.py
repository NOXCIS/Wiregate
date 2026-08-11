"""
Async Database Manager with Connection Pooling
Provides high-performance async database operations for PostgreSQL, Redis, and SQLite.

The ``AsyncSQLiteDatabaseManager`` name is kept as an alias for the canonical
``SQLiteDatabaseManager`` (from ``SqliteManager.py``) so existing imports
continue to work.  The two classes were identical duplicates before the
consolidation.
"""
import json
import logging
from typing import Dict, List, Any, Optional

import asyncpg
import redis.asyncio as aioredis

from ..Config import (
    redis_host, redis_port, redis_db, redis_password,
    postgres_host, postgres_port, postgres_db, postgres_user, postgres_password, postgres_ssl_mode,
)
from .Validation import (
    DatabaseError,
    validate_table_name,
    validate_column_name,
    db_serialize_data,
    db_deserialize_data,
    db_coerce_query_params,
)
from .SqliteManager import SQLiteDatabaseManager
from . import PostgresDdl as ddl

logger = logging.getLogger('wiregate')

# Backwards-compatible alias — both were identical aiosqlite wrappers before
# the consolidation.  The canonical implementation lives in SqliteManager.py.
AsyncSQLiteDatabaseManager = SQLiteDatabaseManager


class AsyncDatabaseManager:
    """Async PostgreSQL primary database with Redis cache layer and connection pooling"""

    dialect = 'postgresql'

    def __init__(self, postgres_config=None, redis_config=None):
        """Initialize async PostgreSQL and Redis connections with pooling"""
        # Use provided config or fallback to environment variables
        self.postgres_config = postgres_config or {
            'host': postgres_host,
            'port': postgres_port,
            'database': postgres_db,
            'user': postgres_user,
            'password': postgres_password,
            'ssl': postgres_ssl_mode
        }
        self.redis_config = redis_config or {
            'host': redis_host,
            'port': redis_port,
            'db': redis_db,
            'password': redis_password
        }
        
        # Initialize connections
        self.pg_pool = None
        self.redis = None
        self._redis_client = None  # Cached async Redis client (reused across operations)
        
        # Cache settings
        self.cache_ttl = 300          # 5 minutes default per-record TTL
        self.table_cache_ttl = 30     # 30 seconds for table-level caches (e.g. get_all_records)
        self.cache_enabled = True
        
    @property
    def redis_client(self):
        """Backward-compatible sync Redis accessor for legacy callers.

        Returns a raw sync ``redis.Redis`` client built from the same
        connection parameters.  Prefer the async ``redis`` pool in new code.
        """
        try:
            import redis as sync_redis
            return sync_redis.Redis(
                host=self.redis_config['host'],
                port=self.redis_config['port'],
                db=self.redis_config['db'],
                password=self.redis_config['password'],
                decode_responses=True,
                socket_connect_timeout=5,
                socket_timeout=5,
            )
        except Exception:
            return None

    async def _get_redis(self):
        """Return (and cache) a single async Redis client backed by the pool.

        Avoids the per-operation construct-and-close overhead that added
        ~1-2 ms to every cache get/set/invalidate call.
        """
        if self._redis_client is not None:
            return self._redis_client
        if not self.redis:
            return None
        self._redis_client = aioredis.Redis(connection_pool=self.redis)
        return self._redis_client
        
    async def init_postgres_pool(self):
        """Initialize PostgreSQL connection pool"""
        try:
            self.pg_pool = await asyncpg.create_pool(
                host=self.postgres_config['host'],
                port=self.postgres_config['port'],
                database=self.postgres_config['database'],
                user=self.postgres_config['user'],
                password=self.postgres_config['password'],
                ssl=self.postgres_config['ssl'],
                min_size=10,
                max_size=40,
                command_timeout=60,
                server_settings={
                    'jit': 'off'  # Disable JIT for better performance with small queries
                }
            )
            logger.info("Successfully created async PostgreSQL connection pool")
        except Exception as e:
            logger.error(f"Failed to create async PostgreSQL pool: {e}")
            raise
    
    async def init_redis_pool(self):
        """Initialize Redis connection pool"""
        try:
            self.redis = aioredis.ConnectionPool.from_url(
                f"redis://:{self.redis_config['password']}@{self.redis_config['host']}:{self.redis_config['port']}/{self.redis_config['db']}",
                decode_responses=True,
                socket_connect_timeout=5,
                socket_timeout=5
            )
            # Test connection via the cached client
            r = await self._get_redis()
            await r.ping()
            logger.info("Successfully created async Redis connection pool")
        except Exception as e:
            logger.error(f"Failed to create async Redis pool: {e}")
            # Continue without Redis if it fails
            self.redis = None
            self.cache_enabled = False
    
    async def get_cache_key(self, table_name: str, record_id: str = None) -> str:
        """Generate Redis cache key for table or record"""
        if record_id:
            return f"wiregate:cache:{table_name}:{record_id}"
        return f"wiregate:cache:{table_name}"

    async def _get_table_cache_key(self, table_name: str) -> str:
        """Generate Redis cache key for a full-table snapshot (used by get_all_records)."""
        return f"wiregate:cache:{table_name}:__all__"
    
    async def _get_from_cache(self, cache_key: str) -> Optional[Dict[str, Any]]:
        """Get data from Redis cache"""
        if not self.cache_enabled or not self.redis:
            return None
        
        try:
            r = await self._get_redis()
            cached_data = await r.get(cache_key)
            if cached_data:
                return json.loads(cached_data)
        except Exception as e:
            logger.debug(f"Cache read error for key {cache_key}: {e}")
        return None
    
    async def _set_cache(self, cache_key: str, data: Dict[str, Any], ttl: int = None) -> bool:
        """Set data in Redis cache"""
        if not self.cache_enabled or not self.redis:
            return False
        
        try:
            ttl = ttl or self.cache_ttl
            r = await self._get_redis()
            await r.setex(cache_key, ttl, json.dumps(data))
            return True
        except Exception as e:
            logger.debug(f"Cache write error for key {cache_key}: {e}")
            return False
    
    async def _invalidate_cache(self, table_name: str, record_id: str = None) -> bool:
        """Invalidate cache entries for a table or specific record"""
        if not self.cache_enabled or not self.redis:
            return False
        
        try:
            r = await self._get_redis()
            if record_id:
                cache_key = await self.get_cache_key(table_name, record_id)
                await r.delete(cache_key)
            else:
                pattern = f"wiregate:cache:{table_name}:*"
                keys = await r.keys(pattern)
                if keys:
                    await r.delete(*keys)
            return True
        except Exception as e:
            logger.debug(f"Cache invalidation error for {table_name}:{record_id}: {e}")
            return False
    
    def _serialize_data_for_db(self, data: Dict[str, Any]) -> Dict[str, Any]:
        """Serialize data for database storage (convert lists to JSON strings)."""
        return db_serialize_data(data)

    def _deserialize_data_from_db(self, data: Dict[str, Any]) -> Dict[str, Any]:
        """Deserialize data from database (convert JSON strings back to lists)."""
        return db_deserialize_data(data)
    
    async def get_all_keys(self) -> List[str]:
        """Get all table names from PostgreSQL"""
        try:
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch("""
                    SELECT table_name 
                    FROM information_schema.tables 
                    WHERE table_schema = 'public' 
                    AND table_name LIKE 'wiregate_%'
                """)
                return [row['table_name'] for row in rows]
        except Exception as e:
            logger.error(f"Failed to get table names: {e}")
            return []
    
    async def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        """Create a table in PostgreSQL"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            async with self.pg_pool.acquire() as conn:
                # Build CREATE TABLE statement
                columns = []
                for col_name, col_type in schema.items():
                    if col_name == 'id':
                        columns.append(f'"{col_name}" VARCHAR PRIMARY KEY')
                    else:
                        # Convert Redis types to PostgreSQL types
                        if 'INT' in col_type.upper():
                            pg_type = 'INTEGER'
                        elif 'FLOAT' in col_type.upper() or 'REAL' in col_type.upper():
                            pg_type = 'REAL'
                        elif 'DATETIME' in col_type.upper():
                            pg_type = 'TIMESTAMP'
                        else:
                            pg_type = 'TEXT'
                        
                        columns.append(f'"{col_name}" {pg_type}')
                
                create_sql = f'CREATE TABLE IF NOT EXISTS "{safe_table_name}" ({", ".join(columns)})'
                await conn.execute(create_sql)
                
                # Invalidate cache for this table
                await self._invalidate_cache(safe_table_name)
                
                logger.info(f"Created table {safe_table_name}")
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to create table {table_name}: {e}")
            raise DatabaseError(f"Failed to create table: {e}")
    
    async def insert_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Insert a record into PostgreSQL and cache in Redis.

        key_column is the conflict-target / primary-key column (defaults to
        "id") for tables keyed by another column (e.g. CPS metrics by pattern_hash).
        """
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            async with self.pg_pool.acquire() as conn:
                # Serialize data for database storage
                serialized_data = self._serialize_data_for_db(data)
                
                # Prepare data for PostgreSQL
                columns = list(serialized_data.keys())
                values = list(serialized_data.values())
                placeholders = [f'${i+1}' for i in range(len(values))]
                
                # Insert into PostgreSQL
                insert_sql = f'''
                    INSERT INTO "{safe_table_name}" ({", ".join([f'"{col}"' for col in columns])})
                    VALUES ({", ".join(placeholders)})
                    ON CONFLICT ("{safe_key_column}") DO UPDATE SET
                    {", ".join([f'"{col}" = EXCLUDED."{col}"' for col in columns if col != safe_key_column])}
                '''
                await conn.execute(insert_sql, *values)
                
                # Cache in Redis (use original data, not serialized)
                cache_key = await self.get_cache_key(safe_table_name, record_id)
                await self._set_cache(cache_key, data)
                
                # Invalidate the table-level snapshot cache
                table_cache_key = await self._get_table_cache_key(safe_table_name)
                r = await self._get_redis()
                if r:
                    await r.delete(table_cache_key)
                
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to insert record {record_id} into {table_name}: {e}")
            raise DatabaseError(f"Failed to insert record: {e}")
    
    async def update_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Update a record in PostgreSQL and cache in Redis.

        key_column selects the WHERE-clause key (defaults to "id") for tables
        keyed by another column (e.g. the CPS metrics table keyed by pattern_hash).
        """
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            async with self.pg_pool.acquire() as conn:
                # Serialize data for database storage
                serialized_data = self._serialize_data_for_db(data)
                
                # Build UPDATE statement
                set_clauses = []
                values = []
                for i, (field, value) in enumerate(serialized_data.items()):
                    set_clauses.append(f'"{field}" = ${i+1}')
                    values.append(value)
                
                values.append(record_id)  # Add record_id for WHERE clause
                
                update_sql = f'''
                    UPDATE "{safe_table_name}" 
                    SET {", ".join(set_clauses)}
                    WHERE "{safe_key_column}" = ${len(values)}
                '''
                await conn.execute(update_sql, *values)
                
                # Invalidate cache for this record
                await self._invalidate_cache(safe_table_name, record_id)
                
                # Invalidate the table-level snapshot cache
                table_cache_key = await self._get_table_cache_key(safe_table_name)
                r = await self._get_redis()
                if r:
                    await r.delete(table_cache_key)
                
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to update record {record_id} in {table_name}: {e}")
            raise DatabaseError(f"Failed to update record: {e}")

    async def update_records_batch(
        self,
        table_name: str,
        updates: List[tuple[str, Dict[str, Any]]],
        key_column: str = "id",
        invalidate_cache: bool = True,
    ) -> bool:
        """Update many records in one transaction with optional single cache flush."""
        if not updates:
            return True
        try:
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            async with self.pg_pool.acquire() as conn:
                async with conn.transaction():
                    for record_id, data in updates:
                        serialized_data = self._serialize_data_for_db(data)
                        set_clauses = []
                        values = []
                        for i, (field, value) in enumerate(serialized_data.items()):
                            set_clauses.append(f'"{field}" = ${i + 1}')
                            values.append(value)
                        values.append(record_id)
                        update_sql = f'''
                            UPDATE "{safe_table_name}"
                            SET {", ".join(set_clauses)}
                            WHERE "{safe_key_column}" = ${len(values)}
                        '''
                        await conn.execute(update_sql, *values)

            if invalidate_cache:
                table_cache_key = await self._get_table_cache_key(safe_table_name)
                r = await self._get_redis()
                if r:
                    await r.delete(table_cache_key)
                for record_id, _ in updates:
                    await self._invalidate_cache(safe_table_name, record_id)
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
        """Insert many records in one transaction with optional single cache flush."""
        if not records:
            return True
        try:
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            first_record = dict(records[0][1])
            first_record[key_column] = records[0][0]
            serialized_first = self._serialize_data_for_db(first_record)
            columns = list(serialized_first.keys())
            placeholders = [f'${i + 1}' for i in range(len(columns))]
            insert_sql = f'''
                INSERT INTO "{safe_table_name}" ({", ".join([f'"{col}"' for col in columns])})
                VALUES ({", ".join(placeholders)})
                ON CONFLICT ("{safe_key_column}") DO UPDATE SET
                {", ".join([f'"{col}" = EXCLUDED."{col}"' for col in columns if col != safe_key_column])}
            '''

            async with self.pg_pool.acquire() as conn:
                async with conn.transaction():
                    for record_id, data in records:
                        record_data = dict(data)
                        record_data[key_column] = record_id
                        serialized_data = self._serialize_data_for_db(record_data)
                        values = [serialized_data[col] for col in columns]
                        await conn.execute(insert_sql, *values)

            if invalidate_cache:
                table_cache_key = await self._get_table_cache_key(safe_table_name)
                r = await self._get_redis()
                if r:
                    await r.delete(table_cache_key)
            return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to bulk insert records into {table_name}: {e}")
            raise DatabaseError(f"Failed to bulk insert records: {e}")
    
    async def delete_record(self, table_name: str, record_id: str, key_column: str = "id") -> bool:
        """Delete a record by its key column (defaults to "id")."""
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            async with self.pg_pool.acquire() as conn:
                delete_sql = f'DELETE FROM "{safe_table_name}" WHERE "{safe_key_column}" = $1'
                result = await conn.execute(delete_sql, record_id)
                
                # Invalidate cache for this record
                await self._invalidate_cache(safe_table_name, record_id)
                
                # Invalidate the table-level snapshot cache
                table_cache_key = await self._get_table_cache_key(safe_table_name)
                r = await self._get_redis()
                if r:
                    await r.delete(table_cache_key)
                
                return result.split()[-1] == '1'  # Check if any rows were affected
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to delete record {record_id} from {table_name}: {e}")
            raise DatabaseError(f"Failed to delete record: {e}")
    
    async def get_record(self, table_name: str, record_id: str, key_column: str = "id") -> Optional[Dict[str, Any]]:
        """Get a single record by its key column (defaults to "id"), cache first."""
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            # Try cache first
            cache_key = await self.get_cache_key(safe_table_name, record_id)
            cached_data = await self._get_from_cache(cache_key)
            if cached_data:
                return cached_data
            
            # If not in cache, get from PostgreSQL
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(f'SELECT * FROM "{safe_table_name}" WHERE "{safe_key_column}" = $1', record_id)
                
                if row:
                    # Convert to dict, deserialize, and cache
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    await self._set_cache(cache_key, deserialized_data)
                    return deserialized_data
                
                return None
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get record {record_id} from {table_name}: {e}")
            raise DatabaseError(f"Failed to get record: {e}")
    
    async def get_all_records(self, table_name: str) -> List[Dict[str, Any]]:
        """Get all records from a table, with table-level Redis read-through cache.

        The table snapshot is cached under a ``__all__`` key with a short TTL
        (table_cache_ttl, default 30 s).  This avoids a full PostgreSQL scan on
        every poll iteration of the background job loop."""
        try:
            safe_table_name = validate_table_name(table_name)

            # Try the table-level cache first
            table_cache_key = await self._get_table_cache_key(safe_table_name)
            cached = await self._get_from_cache(table_cache_key)
            if cached is not None:
                return cached

            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(f'SELECT * FROM "{safe_table_name}"')

                records = []
                for row in rows:
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    records.append(deserialized_data)

                    # Also warm the per-record cache for individual lookups
                    record_id = deserialized_data.get('id')
                    if record_id:
                        record_cache_key = await self.get_cache_key(safe_table_name, record_id)
                        await self._set_cache(record_cache_key, deserialized_data)

                # Cache the full table snapshot
                await self._set_cache(table_cache_key, records, ttl=self.table_cache_ttl)
                return records
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get all records from {table_name}: {e}")
            raise DatabaseError(f"Failed to get all records: {e}")
    
    async def close_connections(self):
        """Close database connections"""
        try:
            if self._redis_client:
                await self._redis_client.close()
                self._redis_client = None
            if self.pg_pool:
                await self.pg_pool.close()
            if self.redis:
                await self.redis.disconnect()
        except Exception as e:
            logger.error(f"Error closing connections: {e}")

    async def close(self):
        """Alias for ``close_connections()`` — matches the interface of ``SQLiteDatabaseManager``."""
        await self.close_connections()

    # =========================================================================
    # Table management
    # =========================================================================

    async def table_exists(self, table_name: str) -> bool:
        """Check if table exists in PostgreSQL."""
        try:
            safe_table_name = validate_table_name(table_name)
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.TABLE_EXISTS_SQL, safe_table_name)
                return row[0]
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to check if table {table_name} exists: {e}")
            raise DatabaseError(f"Failed to check table existence: {e}")

    async def drop_table(self, table_name: str) -> bool:
        """Drop a table from PostgreSQL."""
        try:
            safe_table_name = validate_table_name(table_name)
            async with self.pg_pool.acquire() as conn:
                await conn.execute(f'DROP TABLE IF EXISTS "{safe_table_name}" CASCADE')
                await self._invalidate_cache(safe_table_name)
                logger.debug(f"Dropped table {safe_table_name}")
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to drop table {table_name}: {e}")
            raise DatabaseError(f"Failed to drop table: {e}")

    async def drop_tables(self, table_names: list) -> bool:
        """Drop multiple PostgreSQL tables in one round-trip."""
        if not table_names:
            return True
        try:
            safe_names = [validate_table_name(name) for name in table_names]
            drop_sql = ', '.join(f'"{name}"' for name in safe_names)
            drop_sql = f'DROP TABLE IF EXISTS {drop_sql} CASCADE'
            async with self.pg_pool.acquire() as conn:
                await conn.execute(drop_sql)
                for name in safe_names:
                    await self._invalidate_cache(name)
                logger.debug(f"Dropped tables: {', '.join(table_names)}")
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to drop tables {table_names}: {e}")
            raise DatabaseError(f"Failed to drop tables: {e}")

    async def execute_query(self, query: str, params: tuple = None) -> list:
        """Execute a custom query and return rows as dicts.

        Supports ``%s`` placeholders (psycopg2-style) which are automatically
        converted to ``$1``, ``$2``, ...  for asyncpg compatibility.
        """
        try:
            bound = db_coerce_query_params(params) if params else ()
            sql = query
            if bound:
                idx = 0
                while '%s' in sql:
                    idx += 1
                    sql = sql.replace('%s', f'${idx}', 1)
            async with self.pg_pool.acquire() as conn:
                stripped = sql.lstrip()
                if stripped[:6].upper() in ('SELECT', 'WITH ') or stripped.upper().startswith('SHOW '):
                    rows = await conn.fetch(sql, *bound)
                    return [dict(row) for row in rows]
                await conn.execute(sql, *bound)
                return []
        except Exception as e:
            logger.error(f"Failed to execute query: {e}")
            raise DatabaseError(f"Failed to execute query: {e}") from e

    async def search_records(self, table_name: str, conditions: dict) -> list:
        """Search records based on conditions using PostgreSQL."""
        try:
            safe_table_name = validate_table_name(table_name)
            async with self.pg_pool.acquire() as conn:
                where_clauses = []
                values = []
                for i, (field, value) in enumerate(conditions.items()):
                    safe_field = validate_column_name(field)
                    where_clauses.append(f'"{safe_field}" = ${i+1}')
                    values.append(value)
                where_sql = ' AND '.join(where_clauses) if where_clauses else '1=1'
                search_sql = f'SELECT * FROM "{safe_table_name}" WHERE {where_sql}'
                rows = await conn.fetch(search_sql, *values)
                records = []
                for row in rows:
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    records.append(deserialized_data)
                    record_id = deserialized_data.get('id')
                    if record_id:
                        cache_key = await self.get_cache_key(safe_table_name, record_id)
                        await self._set_cache(cache_key, deserialized_data)
                return records
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to search records in {table_name}: {e}")
            raise DatabaseError(f"Failed to search records: {e}")

    async def get_table_keys(self, table_name: str) -> list:
        """Get all record IDs for a table."""
        try:
            safe_table_name = validate_table_name(table_name)
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(f'SELECT id FROM "{safe_table_name}"')
                return [row['id'] for row in rows]
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get table keys for {table_name}: {e}")
            raise DatabaseError(f"Failed to get table keys: {e}")

    async def delete_keys(self, keys: list) -> int:
        """Delete multiple tables from PostgreSQL."""
        if not keys:
            return 0
        try:
            deleted_count = 0
            async with self.pg_pool.acquire() as conn:
                for table_name in keys:
                    safe_table_name = validate_table_name(table_name)
                    await conn.execute(f'DROP TABLE IF EXISTS "{safe_table_name}" CASCADE')
                    deleted_count += 1
            return deleted_count
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Error deleting tables: {e}")
            raise DatabaseError(f"Failed to delete tables: {e}")

    async def dump_table(self, table_name: str) -> list:
        """Dump table data as SQL INSERT statements (for compatibility)."""
        try:
            records = await self.get_all_records(table_name)
            sql_statements = []
            for record in records:
                columns = list(record.keys())
                values = []
                for col in columns:
                    if record[col] is None:
                        values.append('NULL')
                    elif isinstance(record[col], str):
                        escaped_value = record[col].replace("'", "''")
                        values.append(f"'{escaped_value}'")
                    else:
                        values.append(f"'{record[col]}'")
                columns_quoted = ", ".join([f'"{col}"' for col in columns])
                values_joined = ", ".join(values)
                sql = f'INSERT INTO "{table_name}" ({columns_quoted}) VALUES ({values_joined});'
                sql_statements.append(sql)
            return sql_statements
        except Exception as e:
            logger.error(f"Failed to dump table {table_name}: {e}")
            return []

    async def import_sql_statements(self, sql_statements: list) -> bool:
        """Import SQL statements into PostgreSQL."""
        try:
            async with self.pg_pool.acquire() as conn:
                for sql in sql_statements:
                    if sql.strip().startswith('INSERT INTO'):
                        try:
                            await conn.execute(sql)
                        except Exception as e:
                            logger.warning(f"Failed to execute SQL statement: {sql[:100]}... Error: {e}")
                            continue
                logger.debug(f"Imported {len(sql_statements)} SQL statements")
                return True
        except Exception as e:
            logger.error(f"Failed to import SQL statements: {e}")
            return False

    # =========================================================================
    # PeerJobs / PeerJobLogs tables
    # =========================================================================

    async def create_jobs_table(self) -> bool:
        """Create jobs table in PostgreSQL."""
        try:
            return await self.create_table('PeerJobs', ddl.PEER_JOBS_SCHEMA)
        except Exception as e:
            logger.error(f"Failed to create jobs table: {e}")
            return False

    async def create_logs_table(self) -> bool:
        """Create logs table in PostgreSQL."""
        try:
            return await self.create_table('PeerJobLogs', ddl.PEER_JOB_LOGS_SCHEMA)
        except Exception as e:
            logger.error(f"Failed to create logs table: {e}")
            return False

    # =========================================================================
    # Brute force protection
    # =========================================================================

    async def _ensure_brute_force_table(self) -> bool:
        """Ensure brute_force_attempts table exists in PostgreSQL."""
        try:
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.BRUTE_FORCE_CREATE_SQL)
            return True
        except Exception as e:
            logger.error(f"Failed to create brute force table: {e}")
            return False

    async def get_brute_force_attempts(self, identifier: str) -> dict:
        """Get brute force attempts for an identifier (truly async)."""
        try:
            await self._ensure_brute_force_table()
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.BRUTE_FORCE_GET_SQL, identifier)
                if row:
                    return dict(row)
                return {'attempts': 0, 'locked_until': None, 'last_attempt': None}
        except Exception as e:
            logger.error(f"Failed to get brute force attempts: {e}")
            return {'attempts': 0, 'locked_until': None, 'last_attempt': None}

    async def record_brute_force_attempt(self, identifier: str, max_attempts: int, lockout_time: int) -> bool:
        """Record a brute force attempt (truly async)."""
        try:
            await self._ensure_brute_force_table()
            async with self.pg_pool.acquire() as conn:
                # Check existing
                existing = await conn.fetchrow(
                    "SELECT attempts FROM brute_force_attempts WHERE identifier = $1",
                    identifier,
                )
                if existing:
                    attempts = existing['attempts'] + 1
                    await conn.execute(
                        ddl.BRUTE_FORCE_UPSERT_SQL,
                        identifier, attempts,
                    )
                else:
                    attempts = 1
                    await conn.execute(
                        ddl.BRUTE_FORCE_UPSERT_SQL,
                        identifier, attempts,
                    )
                # Set lockout if max reached
                if attempts >= max_attempts:
                    await conn.execute(ddl.BRUTE_FORCE_SET_LOCKOUT_SQL, lockout_time, identifier)
                return True
        except Exception as e:
            logger.error(f"Failed to record brute force attempt: {e}")
            return False

    async def clear_brute_force_attempts(self, identifier: str) -> bool:
        """Clear brute force attempts for successful authentication (truly async)."""
        try:
            await self._ensure_brute_force_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.BRUTE_FORCE_DELETE_SQL, identifier)
                return True
        except Exception as e:
            logger.error(f"Failed to clear brute force attempts: {e}")
            return False

    async def cleanup_expired_brute_force(self) -> int:
        """Clean up expired brute force records (truly async)."""
        try:
            await self._ensure_brute_force_table()
            async with self.pg_pool.acquire() as conn:
                result = await conn.execute(ddl.BRUTE_FORCE_CLEANUP_SQL)
                # asyncpg execute result: "DELETE N"
                parts = result.split()
                return int(parts[-1]) if parts[-1].isdigit() else 0
        except Exception as e:
            logger.error(f"Failed to cleanup expired brute force records: {e}")
            return 0

    # =========================================================================
    # TLS Pipe Routes Table Methods
    # =========================================================================

    async def _ensure_tlspipe_routes_table(self) -> bool:
        """Ensure tlspipe_routes table exists for shared TLS pipe persistence."""
        try:
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.TABLE_EXISTS_SQL, ddl.TLSPIPE_ROUTES_TABLE_NAME)
                exists = row[0]
                if exists:
                    # Check for primary key
                    pk = await conn.fetchrow("""
                        SELECT EXISTS (
                            SELECT FROM information_schema.table_constraints
                            WHERE table_name = 'tlspipe_routes'
                            AND constraint_type = 'PRIMARY KEY'
                        )
                    """)
                    if not pk[0]:
                        logger.info("Recreating tlspipe_routes table with proper primary key")
                        await conn.execute("DROP TABLE IF EXISTS tlspipe_routes")
                        exists = False
                if not exists:
                    await conn.execute(ddl.TLSPIPE_ROUTES_CREATE_SQL)
                    logger.info("Created tlspipe_routes table")
                return True
        except Exception as e:
            logger.error(f"Failed to ensure tlspipe_routes table: {e}")
            return False

    async def save_tlspipe_route(self, config_name: str, password_encrypted: str,
                                  wireguard_port: int, tls_server_name: str = None) -> bool:
        """Save or update a TLS pipe route."""
        try:
            await self._ensure_tlspipe_routes_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.TLSPIPE_ROUTES_UPSERT_SQL,
                                   config_name, password_encrypted, wireguard_port, tls_server_name)
                logger.debug(f"Saved TLS pipe route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to save TLS pipe route: {e}")
            return False

    async def get_tlspipe_route(self, config_name: str) -> dict | None:
        """Get a TLS pipe route by config name."""
        try:
            await self._ensure_tlspipe_routes_table()
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.TLSPIPE_ROUTES_GET_SQL, config_name)
                return dict(row) if row else None
        except Exception as e:
            logger.error(f"Failed to get TLS pipe route: {e}")
            return None

    async def get_all_tlspipe_routes(self) -> list:
        """Get all enabled TLS pipe routes."""
        try:
            await self._ensure_tlspipe_routes_table()
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(ddl.TLSPIPE_ROUTES_GET_ALL_SQL)
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all TLS pipe routes: {e}")
            return []

    async def delete_tlspipe_route(self, config_name: str) -> bool:
        """Delete a TLS pipe route."""
        try:
            await self._ensure_tlspipe_routes_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.TLSPIPE_ROUTES_DELETE_SQL, config_name)
                logger.debug(f"Deleted TLS pipe route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to delete TLS pipe route: {e}")
            return False

    # =========================================================================
    # WgTcpTunnel Routes Table Methods
    # =========================================================================

    async def _ensure_wgtcptunnel_routes_table(self) -> bool:
        """Ensure wgtcptunnel_routes table exists for TCP tunnel persistence."""
        try:
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.TABLE_EXISTS_SQL, ddl.WGTCPTUNNEL_ROUTES_TABLE_NAME)
                exists = row[0]
                if not exists:
                    await conn.execute(ddl.WGTCPTUNNEL_ROUTES_CREATE_SQL)
                    logger.info("Created wgtcptunnel_routes table")
                else:
                    # Add TLS columns if they don't exist
                    for column, col_type in ddl.WGTCPTUNNEL_TLS_MIGRATIONS:
                        try:
                            await conn.execute(f"ALTER TABLE wgtcptunnel_routes ADD COLUMN IF NOT EXISTS {column} {col_type}")
                        except Exception:
                            pass
                return True
        except Exception as e:
            logger.error(f"Failed to ensure wgtcptunnel_routes table: {e}")
            return False

    async def save_wgtcptunnel_route(self, config_name: str, tcp_port: int,
                                      wireguard_port: int, use_websocket: bool = False,
                                      max_connections: int = None, max_queue_size: int = None,
                                      use_tls: bool = False, tls_cert_path: str = None,
                                      tls_key_path: str = None, tls_ca_path: str = None,
                                      thread_count: int = None, cpu_affinity: str = None,
                                      bind_address: str = "0.0.0.0") -> bool:
        """Save or update a wg-tcp-tunnel route."""
        try:
            await self._ensure_wgtcptunnel_routes_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.WGTCPTUNNEL_ROUTES_UPSERT_SQL,
                                   config_name, tcp_port, wireguard_port,
                                   1 if use_websocket else 0,
                                   max_connections, max_queue_size,
                                   1 if use_tls else 0,
                                   tls_cert_path, tls_key_path, tls_ca_path,
                                   bind_address)
                logger.debug(f"Saved wg-tcp-tunnel route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to save wg-tcp-tunnel route: {e}")
            return False

    async def get_wgtcptunnel_route(self, config_name: str) -> dict | None:
        """Get a wg-tcp-tunnel route by config name."""
        try:
            await self._ensure_wgtcptunnel_routes_table()
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.WGTCPTUNNEL_ROUTES_GET_SQL, config_name)
                return dict(row) if row else None
        except Exception as e:
            logger.error(f"Failed to get wg-tcp-tunnel route: {e}")
            return None

    async def get_all_wgtcptunnel_routes(self) -> list:
        """Get all enabled wg-tcp-tunnel routes."""
        try:
            await self._ensure_wgtcptunnel_routes_table()
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(ddl.WGTCPTUNNEL_ROUTES_GET_ALL_SQL)
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all wg-tcp-tunnel routes: {e}")
            return []

    async def delete_wgtcptunnel_route(self, config_name: str) -> bool:
        """Delete a wg-tcp-tunnel route."""
        try:
            await self._ensure_wgtcptunnel_routes_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.WGTCPTUNNEL_ROUTES_DELETE_SQL, config_name)
                logger.debug(f"Deleted wg-tcp-tunnel route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to delete wg-tcp-tunnel route: {e}")
            return False

    # =========================================================================
    # Cloudflare Tunnel Routes Table Methods
    # =========================================================================

    async def _ensure_cloudflare_tunnels_table(self) -> bool:
        """Ensure cloudflare_tunnels table exists for Cloudflare tunnel persistence."""
        try:
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.TABLE_EXISTS_SQL, ddl.CLOUDFLARE_TUNNELS_TABLE_NAME)
                exists = row[0]
                if not exists:
                    await conn.execute(ddl.CLOUDFLARE_TUNNELS_CREATE_SQL)
                    logger.info("Created cloudflare_tunnels table")
                else:
                    # Add columns if they don't exist (migration for existing tables)
                    for column, col_type in ddl.CLOUDFLARE_TUNNELS_MIGRATIONS:
                        try:
                            await conn.execute(f"ALTER TABLE cloudflare_tunnels ADD COLUMN IF NOT EXISTS {column} {col_type}")
                        except Exception:
                            pass
                return True
        except Exception as e:
            logger.error(f"Failed to ensure cloudflare_tunnels table: {e}")
            return False

    async def save_cloudflare_tunnel(self, config_name: str, tunnel_id: str = None,
                                     tunnel_name: str = None, zone: str = None,
                                     hostname: str = None, service_port: int = None,
                                     token_enc: str = None, managed: str = 'api',
                                     service_token_id: str = None,
                                     status: str = 'pending') -> bool:
        """Save or update a Cloudflare tunnel route."""
        try:
            await self._ensure_cloudflare_tunnels_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.CLOUDFLARE_TUNNELS_UPSERT_SQL,
                                   config_name, tunnel_id, tunnel_name, zone,
                                   hostname, service_port, token_enc, managed,
                                   service_token_id, status)
                logger.debug(f"Saved Cloudflare tunnel route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to save Cloudflare tunnel route: {e}")
            return False

    async def get_cloudflare_tunnel(self, config_name: str) -> dict | None:
        """Get a Cloudflare tunnel route by config name."""
        try:
            await self._ensure_cloudflare_tunnels_table()
            async with self.pg_pool.acquire() as conn:
                row = await conn.fetchrow(ddl.CLOUDFLARE_TUNNELS_GET_SQL, config_name)
                return dict(row) if row else None
        except Exception as e:
            logger.error(f"Failed to get Cloudflare tunnel route: {e}")
            return None

    async def get_all_cloudflare_tunnels(self) -> list:
        """Get all enabled Cloudflare tunnel routes."""
        try:
            await self._ensure_cloudflare_tunnels_table()
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(ddl.CLOUDFLARE_TUNNELS_GET_ALL_SQL)
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all Cloudflare tunnel routes: {e}")
            return []

    async def delete_cloudflare_tunnel(self, config_name: str) -> bool:
        """Delete a Cloudflare tunnel route."""
        try:
            await self._ensure_cloudflare_tunnels_table()
            async with self.pg_pool.acquire() as conn:
                await conn.execute(ddl.CLOUDFLARE_TUNNELS_DELETE_SQL, config_name)
                logger.debug(f"Deleted Cloudflare tunnel route for {config_name}")
                return True
        except Exception as e:
            logger.error(f"Failed to delete Cloudflare tunnel route: {e}")
            return False


