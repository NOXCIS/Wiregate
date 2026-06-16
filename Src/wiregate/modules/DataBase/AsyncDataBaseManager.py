"""
Async Database Manager with Connection Pooling
Provides high-performance async database operations for PostgreSQL, Redis, and SQLite.

The ``AsyncSQLiteDatabaseManager`` name is kept as an alias for the canonical
``SQLiteDatabaseManager`` (from ``sqlite_manager.py``) so existing imports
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
    DASHBOARD_TYPE,
)
from .validation import DatabaseError, validate_table_name, validate_column_name, db_serialize_data, db_deserialize_data
from .sqlite_manager import SQLiteDatabaseManager

logger = logging.getLogger('wiregate')

# Backwards-compatible alias — both were identical aiosqlite wrappers before
# the consolidation.  The canonical implementation lives in sqlite_manager.py.
AsyncSQLiteDatabaseManager = SQLiteDatabaseManager


class AsyncDatabaseManager:
    """Async PostgreSQL primary database with Redis cache layer and connection pooling"""
    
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
        
        # Cache settings
        self.cache_ttl = 300  # 5 minutes default TTL
        self.cache_enabled = True
        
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
                max_size=20,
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
            # Test connection
            redis_client = aioredis.Redis(connection_pool=self.redis)
            await redis_client.ping()
            await redis_client.close()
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
    
    async def _get_from_cache(self, cache_key: str) -> Optional[Dict[str, Any]]:
        """Get data from Redis cache"""
        if not self.cache_enabled or not self.redis:
            return None
        
        try:
            redis_client = aioredis.Redis(connection_pool=self.redis)
            cached_data = await redis_client.get(cache_key)
            await redis_client.close()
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
            redis_client = aioredis.Redis(connection_pool=self.redis)
            await redis_client.setex(cache_key, ttl, json.dumps(data))
            await redis_client.close()
            return True
        except Exception as e:
            logger.debug(f"Cache write error for key {cache_key}: {e}")
            return False
    
    async def _invalidate_cache(self, table_name: str, record_id: str = None) -> bool:
        """Invalidate cache entries for a table or specific record"""
        if not self.cache_enabled or not self.redis:
            return False
        
        try:
            redis_client = aioredis.Redis(connection_pool=self.redis)
            if record_id:
                # Invalidate specific record
                cache_key = await self.get_cache_key(table_name, record_id)
                await redis_client.delete(cache_key)
            else:
                # Invalidate all records for table
                pattern = f"wiregate:cache:{table_name}:*"
                keys = await redis_client.keys(pattern)
                if keys:
                    await redis_client.delete(*keys)
            await redis_client.close()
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
                
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to update record {record_id} in {table_name}: {e}")
            raise DatabaseError(f"Failed to update record: {e}")
    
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
        """Get all records from a table (PostgreSQL with optional caching)"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            async with self.pg_pool.acquire() as conn:
                rows = await conn.fetch(f'SELECT * FROM "{safe_table_name}"')
                
                records = []
                for row in rows:
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    records.append(deserialized_data)
                    
                    # Cache individual records
                    record_id = deserialized_data.get('id')
                    if record_id:
                        cache_key = await self.get_cache_key(safe_table_name, record_id)
                        await self._set_cache(cache_key, deserialized_data)
                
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
            if self.pg_pool:
                await self.pg_pool.close()
            if self.redis:
                await self.redis.disconnect()
        except Exception as e:
            logger.error(f"Error closing connections: {e}")

    async def close(self):
        """Alias for ``close_connections()`` — matches the interface of ``SQLiteDatabaseManager``."""
        await self.close_connections()


# Global async database manager instance
_async_db_manager = None

async def get_async_db_manager():
    """Get or create the global async database manager instance.

    In **simple** mode, returns the canonical ``SQLiteDatabaseManager``
    (from ``sqlite_manager.py``) after calling its async ``_init_sqlite()``.

    In **scale** mode, returns an ``AsyncDatabaseManager`` with connection
    pools for both PostgreSQL (asyncpg) and Redis (redis.asyncio).
    """
    global _async_db_manager
    if _async_db_manager is None:
        if DASHBOARD_TYPE.lower() == 'simple':
            logger.info("Using async SQLite database manager (simple mode)")
            _async_db_manager = SQLiteDatabaseManager()
            await _async_db_manager._init_sqlite()
        else:
            logger.info("Using async PostgreSQL + Redis database manager (scale mode)")
            _async_db_manager = AsyncDatabaseManager()
            await _async_db_manager.init_postgres_pool()
            await _async_db_manager.init_redis_pool()
    return _async_db_manager


async def init_async_db():
    """Initialize the async database manager (called from FastAPI lifespan).

    On failure, installs a ``NoOpAsyncManager`` stub so the application can
    continue running with degraded database functionality rather than crashing.
    """
    try:
        manager = await get_async_db_manager()
        if isinstance(manager, SQLiteDatabaseManager):
            logger.info("Async SQLite database manager initialized successfully")
        else:
            logger.info("Async PostgreSQL + Redis database manager initialized successfully")
    except Exception as e:
        logger.error(f"Failed to initialize async database manager: {e}")
        class NoOpAsyncManager:
            async def __getattr__(self, name):
                if name in ('get_all_records', 'get_restricted_peers', 'get_peers'):
                    return lambda *args, **kwargs: []
                elif name in ('search_peer', 'get_peer'):
                    return lambda *args, **kwargs: None
                elif name in ('insert_peer', 'update_peer', 'delete_peer',
                              'create_database', 'drop_database', 'migrate_database'):
                    return lambda *args, **kwargs: True
                else:
                    return lambda *args, **kwargs: None

        _async_db_manager = NoOpAsyncManager()
