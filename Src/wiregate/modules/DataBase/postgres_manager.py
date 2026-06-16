"""PostgreSQL database manager with Redis cache layer.

Extracted from DataBaseManager.py. Re-exported there so existing
``from ...DataBaseManager import DatabaseManager`` keeps working.
"""

import redis
import json
import logging
from typing import Dict, List, Any, Optional
from datetime import datetime

import psycopg2
import psycopg2.extras

from ..Config import (
    redis_host, redis_port, redis_db, redis_password,
    postgres_host, postgres_port, postgres_db, postgres_user, postgres_password, postgres_ssl_mode,
)
from .validation import DatabaseError, validate_table_name, validate_column_name, db_serialize_data, db_deserialize_data

logger = logging.getLogger('wiregate')


class DatabaseManager:
    """PostgreSQL primary database with Redis cache layer for WireGate"""
    
    def __init__(self, postgres_config=None, redis_config=None):
        """Initialize PostgreSQL and Redis connections"""
        # Use provided config or fallback to environment variables
        # Avoid circular import by not importing DashboardConfig here
        self.postgres_config = postgres_config or {
            'host': postgres_host,
            'port': postgres_port,
            'database': postgres_db,
            'user': postgres_user,
            'password': postgres_password,
            'sslmode': postgres_ssl_mode
        }
        self.redis_config = redis_config or {
            'host': redis_host,
            'port': redis_port,
            'db': redis_db,
            'password': redis_password
        }
        
        # Initialize connections
        self._init_postgres()
        self._init_redis()
        
        # Cache settings
        self.cache_ttl = 300  # 5 minutes default TTL
        self.cache_enabled = True
        
    _MAX_RECONNECT_ATTEMPTS = 3
    _RECONNECT_BACKOFF_SECS = 1          # base; doubles each retry
    _MAX_STARTUP_ATTEMPTS = 10
    _STARTUP_BACKOFF_BASE = 1            # base; doubles each retry
    _STARTUP_BACKOFF_CAP = 30            # max seconds between retries

    def _init_postgres(self):
        """Initialize PostgreSQL connection with retry for startup race conditions.

        Docker's depends_on/service_healthy guarantees the Postgres *container*
        is up, but the overlay network route may not be ready by the time
        Python's module-level imports trigger the first connection attempt.
        Retrying here avoids a permanent NoOpManager fallback.
        """
        import time as _time
        last_err = None
        for attempt in range(1, self._MAX_STARTUP_ATTEMPTS + 1):
            try:
                self.postgres_conn = psycopg2.connect(**self.postgres_config)
                self.postgres_conn.autocommit = True
                if attempt > 1:
                    logger.info("Successfully connected to PostgreSQL (attempt %d/%d)",
                                attempt, self._MAX_STARTUP_ATTEMPTS)
                else:
                    logger.info("Successfully connected to PostgreSQL")
                return
            except Exception as e:
                last_err = e
                if attempt < self._MAX_STARTUP_ATTEMPTS:
                    backoff = min(
                        self._STARTUP_BACKOFF_BASE * (2 ** (attempt - 1)),
                        self._STARTUP_BACKOFF_CAP,
                    )
                    logger.warning(
                        "PostgreSQL not ready (attempt %d/%d): %s — retrying in %ds",
                        attempt, self._MAX_STARTUP_ATTEMPTS, e, backoff,
                    )
                    _time.sleep(backoff)
                else:
                    logger.error(
                        "Failed to connect to PostgreSQL after %d attempts: %s",
                        self._MAX_STARTUP_ATTEMPTS, e,
                    )
        raise last_err

    def _ensure_postgres_conn(self):
        """Re-establish the PostgreSQL connection if it has been lost.

        psycopg2 exposes `.closed` (0 = open, >0 = broken / closed) and
        `.status` (STATUS_READY / STATUS_IN_TRANSACTION / …). A brief
        network blip between containers (e.g. Docker DNS hiccup) sets
        `closed != 0` and every subsequent query fails with
        ``OperationalError: connection already closed`` until the process
        is restarted.  This method detects that state and reconnects
        in-place so the next query succeeds transparently.
        """
        import time as _time
        if self.postgres_conn is not None and self.postgres_conn.closed == 0:
            return  # healthy

        for attempt in range(1, self._MAX_RECONNECT_ATTEMPTS + 1):
            try:
                logger.warning(
                    "PostgreSQL connection lost (closed=%s); reconnecting (attempt %d/%d)…",
                    getattr(self.postgres_conn, 'closed', '?'),
                    attempt,
                    self._MAX_RECONNECT_ATTEMPTS,
                )
                self.postgres_conn = psycopg2.connect(**self.postgres_config)
                self.postgres_conn.autocommit = True
                logger.info("PostgreSQL reconnected successfully")
                return
            except psycopg2.OperationalError as e:
                if attempt < self._MAX_RECONNECT_ATTEMPTS:
                    backoff = self._RECONNECT_BACKOFF_SECS * (2 ** (attempt - 1))
                    logger.warning("Reconnect attempt %d failed: %s; retrying in %ss", attempt, e, backoff)
                    _time.sleep(backoff)
                else:
                    logger.error("All %d PostgreSQL reconnect attempts failed", self._MAX_RECONNECT_ATTEMPTS)
                    raise
    
    def _init_redis(self):
        """Initialize Redis connection"""
        try:
            self.redis_client = redis.Redis(
                host=self.redis_config['host'],
                port=self.redis_config['port'],
                db=self.redis_config['db'],
                password=self.redis_config['password'],
                decode_responses=True,
                socket_connect_timeout=5,
                socket_timeout=5
            )
            # Test connection
            self.redis_client.ping()
            logger.info("Successfully connected to Redis")
        except Exception as e:
            logger.error(f"Failed to connect to Redis: {e}")
            # Continue without Redis if it fails
            self.redis_client = None
            self.cache_enabled = False
    
    def get_cache_key(self, table_name: str, record_id: str = None) -> str:
        """Generate Redis cache key for table or record"""
        if record_id:
            return f"wiregate:cache:{table_name}:{record_id}"
        return f"wiregate:cache:{table_name}"
    
    def _get_from_cache(self, cache_key: str) -> Optional[Dict[str, Any]]:
        """Get data from Redis cache"""
        if not self.cache_enabled or not self.redis_client:
            return None
        
        try:
            cached_data = self.redis_client.get(cache_key)
            if cached_data:
                return json.loads(cached_data)
        except Exception as e:
            logger.debug(f"Cache read error for key {cache_key}: {e}")
        return None
    
    def _set_cache(self, cache_key: str, data: Dict[str, Any], ttl: int = None) -> bool:
        """Set data in Redis cache"""
        if not self.cache_enabled or not self.redis_client:
            return False
        
        try:
            ttl = ttl or self.cache_ttl
            self.redis_client.setex(cache_key, ttl, json.dumps(data))
            return True
        except Exception as e:
            logger.debug(f"Cache write error for key {cache_key}: {e}")
            return False
    
    def _invalidate_cache(self, table_name: str, record_id: str = None) -> bool:
        """Invalidate cache entries for a table or specific record"""
        if not self.cache_enabled or not self.redis_client:
            return False
        
        try:
            if record_id:
                # Invalidate specific record
                cache_key = self.get_cache_key(table_name, record_id)
                self.redis_client.delete(cache_key)
            else:
                # Invalidate all records for table
                pattern = f"wiregate:cache:{table_name}:*"
                keys = self.redis_client.keys(pattern)
                if keys:
                    self.redis_client.delete(*keys)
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
    
    def get_all_keys(self) -> List[str]:
        """Get all table names from PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT table_name 
                    FROM information_schema.tables 
                    WHERE table_schema = 'public' 
                    AND table_name LIKE 'wiregate_%'
                """)
                tables = [row[0] for row in cursor.fetchall()]
                return tables
        except Exception as e:
            logger.error(f"Failed to get table names: {e}")
            return []
    
    def delete_keys(self, keys: List[str]) -> int:
        """Delete multiple tables from PostgreSQL"""
        if not keys:
            return 0
        try:
            deleted_count = 0
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                for table_name in keys:
                    # Validate table name to prevent SQL injection
                    safe_table_name = validate_table_name(table_name)
                    cursor.execute(f'DROP TABLE IF EXISTS "{safe_table_name}" CASCADE')
                    deleted_count += 1
            return deleted_count
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Error deleting tables: {e}")
            raise DatabaseError(f"Failed to delete tables: {e}")
    
    def get_table_keys(self, table_name: str) -> List[str]:
        """Get all record IDs for a table"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute(f'SELECT id FROM "{safe_table_name}"')
                return [row[0] for row in cursor.fetchall()]
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get table keys for {table_name}: {e}")
            raise DatabaseError(f"Failed to get table keys: {e}")
    
    def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        """Create a table in PostgreSQL"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                # Build CREATE TABLE statement
                columns = []
                for col_name, col_type in schema.items():
                    col_type_upper = col_type.upper()
                    
                    # Check if this column has PRIMARY KEY constraint
                    is_primary_key = 'PRIMARY KEY' in col_type_upper
                    
                    if col_name == 'id' or is_primary_key:
                        # Handle primary key columns
                        if 'VARCHAR' in col_type_upper:
                            columns.append(f'"{col_name}" VARCHAR PRIMARY KEY')
                        else:
                            columns.append(f'"{col_name}" TEXT PRIMARY KEY')
                    else:
                        # Convert Redis types to PostgreSQL types
                        if 'INT' in col_type_upper:
                            pg_type = 'INTEGER'
                            # Preserve DEFAULT if specified
                            if 'DEFAULT' in col_type_upper:
                                default_match = col_type.split('DEFAULT')
                                if len(default_match) > 1:
                                    pg_type = f"INTEGER DEFAULT {default_match[1].strip()}"
                        elif 'FLOAT' in col_type_upper or 'REAL' in col_type_upper:
                            pg_type = 'REAL'
                        elif 'DATETIME' in col_type_upper or 'TIMESTAMP' in col_type_upper:
                            pg_type = 'TIMESTAMP'
                            if 'DEFAULT CURRENT_TIMESTAMP' in col_type_upper:
                                pg_type = 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
                        else:
                            pg_type = 'TEXT'
                            # Preserve NOT NULL if specified
                            if 'NOT NULL' in col_type_upper:
                                pg_type = 'TEXT NOT NULL'
                        
                        columns.append(f'"{col_name}" {pg_type}')
                
                create_sql = f'CREATE TABLE IF NOT EXISTS "{safe_table_name}" ({", ".join(columns)})'
                cursor.execute(create_sql)
                
                # Invalidate cache for this table
                self._invalidate_cache(safe_table_name)
                
                logger.debug(f"Created table {safe_table_name}")
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to create table {table_name}: {e}")
            raise DatabaseError(f"Failed to create table: {e}")
    
    def _ensure_brute_force_table(self) -> bool:
        """Ensure brute_force_attempts table exists in PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    CREATE TABLE IF NOT EXISTS brute_force_attempts (
                        identifier VARCHAR(255) PRIMARY KEY,
                        attempts INTEGER DEFAULT 0,
                        locked_until TIMESTAMP,
                        last_attempt TIMESTAMP,
                        updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                    )
                """)
            return True
        except Exception as e:
            logger.error(f"Failed to create brute force table: {e}")
            return False
    
    async def get_brute_force_attempts(self, identifier: str) -> Dict[str, Any]:
        """Get brute force attempts for an identifier"""
        try:
            self._ensure_brute_force_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT attempts, locked_until, last_attempt 
                    FROM brute_force_attempts 
                    WHERE identifier = %s
                """, (identifier,))
                result = cursor.fetchone()
                
                if result:
                    return dict(result)
                return {'attempts': 0, 'locked_until': None, 'last_attempt': None}
        except Exception as e:
            logger.error(f"Failed to get brute force attempts: {e}")
            return {'attempts': 0, 'locked_until': None, 'last_attempt': None}
    
    async def record_brute_force_attempt(self, identifier: str, max_attempts: int, lockout_time: int) -> bool:
        """Record a brute force attempt"""
        try:
            self._ensure_brute_force_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                # Check if record exists
                cursor.execute("SELECT attempts FROM brute_force_attempts WHERE identifier = %s", (identifier,))
                result = cursor.fetchone()
                
                if result:
                    # Update existing record
                    attempts = result[0] + 1
                    cursor.execute("""
                        UPDATE brute_force_attempts 
                        SET attempts = %s, last_attempt = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP
                        WHERE identifier = %s
                    """, (attempts, identifier))
                else:
                    # Insert new record
                    attempts = 1
                    cursor.execute("""
                        INSERT INTO brute_force_attempts (identifier, attempts, last_attempt)
                        VALUES (%s, %s, CURRENT_TIMESTAMP)
                    """, (identifier, attempts))
                
                # If max attempts reached, set lockout
                if attempts >= max_attempts:
                    cursor.execute("""
                        UPDATE brute_force_attempts 
                        SET locked_until = CURRENT_TIMESTAMP + INTERVAL '%s seconds'
                        WHERE identifier = %s
                    """, (lockout_time, identifier))
                
                return True
        except Exception as e:
            logger.error(f"Failed to record brute force attempt: {e}")
            return False
    
    async def clear_brute_force_attempts(self, identifier: str) -> bool:
        """Clear brute force attempts for successful authentication"""
        try:
            self._ensure_brute_force_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("DELETE FROM brute_force_attempts WHERE identifier = %s", (identifier,))
                return True
        except Exception as e:
            logger.error(f"Failed to clear brute force attempts: {e}")
            return False
    
    async def cleanup_expired_brute_force(self) -> int:
        """Clean up expired brute force records"""
        try:
            self._ensure_brute_force_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    DELETE FROM brute_force_attempts 
                    WHERE locked_until IS NOT NULL AND locked_until < CURRENT_TIMESTAMP
                """)
                return cursor.rowcount
        except Exception as e:
            logger.error(f"Failed to cleanup expired brute force records: {e}")
            return 0
    
    def table_exists(self, table_name: str) -> bool:
        """Check if table exists in PostgreSQL"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT EXISTS (
                        SELECT FROM information_schema.tables 
                        WHERE table_schema = 'public' 
                        AND table_name = %s
                    )
                """, (safe_table_name,))
                return cursor.fetchone()[0]
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to check if table {table_name} exists: {e}")
            raise DatabaseError(f"Failed to check table existence: {e}")
    
    def drop_table(self, table_name: str) -> bool:
        """Drop a table from PostgreSQL"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute(f'DROP TABLE IF EXISTS "{safe_table_name}" CASCADE')
                
                # Invalidate cache for this table
                self._invalidate_cache(safe_table_name)
                
                logger.debug(f"Dropped table {safe_table_name}")
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to drop table {table_name}: {e}")
            raise DatabaseError(f"Failed to drop table: {e}")
    
    def insert_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Insert a record into PostgreSQL and cache in Redis.

        key_column is the conflict-target / primary-key column (defaults to
        "id") for tables keyed by another column (e.g. CPS metrics by pattern_hash).
        """
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                # Serialize data for database storage
                serialized_data = self._serialize_data_for_db(data)
                
                # Prepare data for PostgreSQL
                columns = list(serialized_data.keys())
                values = list(serialized_data.values())
                placeholders = ['%s'] * len(values)
                
                # Insert into PostgreSQL
                insert_sql = f'''
                    INSERT INTO "{safe_table_name}" ({", ".join([f'"{col}"' for col in columns])})
                    VALUES ({", ".join(placeholders)})
                    ON CONFLICT ("{safe_key_column}") DO UPDATE SET
                    {", ".join([f'"{col}" = EXCLUDED."{col}"' for col in columns if col != safe_key_column])}
                '''
                cursor.execute(insert_sql, values)
                
                # Cache in Redis (use original data, not serialized)
                cache_key = self.get_cache_key(safe_table_name, record_id)
                self._set_cache(cache_key, data)
                
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to insert record {record_id} into {table_name}: {e}")
            raise DatabaseError(f"Failed to insert record: {e}")
    
    def update_record(self, table_name: str, record_id: str, data: Dict[str, Any], key_column: str = "id") -> bool:
        """Update a record in PostgreSQL and cache in Redis.

        key_column selects the WHERE-clause key (defaults to "id") for tables
        keyed by another column (e.g. the CPS metrics table keyed by pattern_hash).
        """
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                # Serialize data for database storage
                serialized_data = self._serialize_data_for_db(data)

                # Build UPDATE statement
                set_clauses = []
                values = []
                for field, value in serialized_data.items():
                    set_clauses.append(f'"{field}" = %s')
                    values.append(value)

                values.append(record_id)  # Add record_id for WHERE clause

                update_sql = f'''
                    UPDATE "{safe_table_name}"
                    SET {", ".join(set_clauses)}
                    WHERE "{safe_key_column}" = %s
                '''
                cursor.execute(update_sql, values)
                
                # Invalidate cache for this record
                self._invalidate_cache(safe_table_name, record_id)
                
                return True
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to update record {record_id} in {table_name}: {e}")
            raise DatabaseError(f"Failed to update record: {e}")
    
    def delete_record(self, table_name: str, record_id: str, key_column: str = "id") -> bool:
        """Delete a record by its key column (defaults to "id")."""
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                delete_sql = f'DELETE FROM "{safe_table_name}" WHERE "{safe_key_column}" = %s'
                cursor.execute(delete_sql, (record_id,))
                
                # Invalidate cache for this record
                self._invalidate_cache(safe_table_name, record_id)
                
                return cursor.rowcount > 0
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to delete record {record_id} from {table_name}: {e}")
            raise DatabaseError(f"Failed to delete record: {e}")
    
    def get_record(self, table_name: str, record_id: str, key_column: str = "id") -> Optional[Dict[str, Any]]:
        """Get a single record by its key column (defaults to "id"), cache first."""
        try:
            # Validate table/column names to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            safe_key_column = validate_column_name(key_column)

            # Try cache first
            cache_key = self.get_cache_key(safe_table_name, record_id)
            cached_data = self._get_from_cache(cache_key)
            if cached_data:
                return cached_data

            self._ensure_postgres_conn()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute(f'SELECT * FROM "{safe_table_name}" WHERE "{safe_key_column}" = %s', (record_id,))
                row = cursor.fetchone()
                
                if row:
                    # Convert to dict, deserialize, and cache
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    self._set_cache(cache_key, deserialized_data)
                    return deserialized_data
                
                return None
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get record {record_id} from {table_name}: {e}")
            raise DatabaseError(f"Failed to get record: {e}")
    
    def get_all_records(self, table_name: str) -> List[Dict[str, Any]]:
        """Get all records from a table (PostgreSQL with optional caching)"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute(f'SELECT * FROM "{safe_table_name}"')
                rows = cursor.fetchall()
                
                records = []
                for row in rows:
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    records.append(deserialized_data)
                    
                    record_id = deserialized_data.get('id')
                    if record_id:
                        cache_key = self.get_cache_key(safe_table_name, record_id)
                        self._set_cache(cache_key, deserialized_data)
                
                return records
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to get all records from {table_name}: {e}")
            raise DatabaseError(f"Failed to get all records: {e}")
    
    def search_records(self, table_name: str, conditions: Dict[str, Any]) -> List[Dict[str, Any]]:
        """Search records based on conditions using PostgreSQL"""
        try:
            # Validate table name to prevent SQL injection
            safe_table_name = validate_table_name(table_name)
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                where_clauses = []
                values = []
                for field, value in conditions.items():
                    safe_field = validate_column_name(field)
                    where_clauses.append(f'"{safe_field}" = %s')
                    values.append(value)
                
                where_sql = ' AND '.join(where_clauses) if where_clauses else '1=1'
                search_sql = f'SELECT * FROM "{safe_table_name}" WHERE {where_sql}'
                
                cursor.execute(search_sql, values)
                rows = cursor.fetchall()
                
                records = []
                for row in rows:
                    data = dict(row)
                    deserialized_data = self._deserialize_data_from_db(data)
                    records.append(deserialized_data)
                    
                    # Cache individual records
                    record_id = deserialized_data.get('id')
                    if record_id:
                        cache_key = self.get_cache_key(safe_table_name, record_id)
                        self._set_cache(cache_key, deserialized_data)
                
                return records
        except ValueError as e:
            logger.error(f"Invalid table name: {e}")
            raise DatabaseError(str(e))
        except Exception as e:
            logger.error(f"Failed to search records in {table_name}: {e}")
            raise DatabaseError(f"Failed to search records: {e}")
    
    def close_connections(self):
        """Close database connections"""
        try:
            if hasattr(self, 'postgres_conn'):
                self.postgres_conn.close()
            if hasattr(self, 'redis_client') and self.redis_client:
                self.redis_client.close()
        except Exception as e:
            logger.error(f"Error closing connections: {e}")
    
    def __del__(self):
        """Cleanup connections on object destruction"""
        self.close_connections()
    
    def _ensure_migrations_table(self):
        """Ensure migrations tracking table exists"""
        try:
            self._ensure_postgres_conn()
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
        except Exception as e:
            logger.error(f"Failed to create migrations table: {e}")
            raise
    
    def set_migration_flag(self, migration_type: str, source_path: str = None) -> bool:
        """Set migration flag to track completed migrations in PostgreSQL"""
        try:
            # Ensure migrations table exists
            self._ensure_migrations_table()
            
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                migration_data = {
                    'migration_type': migration_type,
                    'completed': True,
                    'timestamp': datetime.now(),
                    'source_path': source_path or '',
                    'version': '1.0'
                }
                
                cursor.execute("""
                    INSERT INTO wiregate_migrations (migration_type, completed, timestamp, source_path, version)
                    VALUES (%(migration_type)s, %(completed)s, %(timestamp)s, %(source_path)s, %(version)s)
                    ON CONFLICT (migration_type) DO UPDATE SET
                    completed = EXCLUDED.completed,
                    timestamp = EXCLUDED.timestamp,
                    source_path = EXCLUDED.source_path,
                    version = EXCLUDED.version
                """, migration_data)
                
                logger.debug(f"Set migration flag for {migration_type}")
                return True
        except Exception as e:
            logger.error(f"Failed to set migration flag for {migration_type}: {e}")
            return False
    
    def is_migration_completed(self, migration_type: str) -> bool:
        """Check if migration has been completed in PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT completed FROM wiregate_migrations 
                    WHERE migration_type = %s
                """, (migration_type,))
                result = cursor.fetchone()
                return result[0] if result else False
        except Exception as e:
            logger.error(f"Failed to check migration status for {migration_type}: {e}")
            return False
    
    def get_migration_info(self, migration_type: str) -> Optional[Dict[str, Any]]:
        """Get migration information from PostgreSQL"""
        try:
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT * FROM wiregate_migrations 
                    WHERE migration_type = %s
                """, (migration_type,))
                row = cursor.fetchone()
                return dict(row) if row else None
        except Exception as e:
            logger.error(f"Failed to get migration info for {migration_type}: {e}")
            return None
    
    def reset_migration_flag(self, migration_type: str) -> bool:
        """Reset migration flag to allow re-migration in PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    DELETE FROM wiregate_migrations 
                    WHERE migration_type = %s
                """, (migration_type,))
                
                if cursor.rowcount > 0:
                    logger.debug(f"Reset migration flag for {migration_type}")
                    return True
                else:
                    logger.warning(f"Migration flag for {migration_type} was not found")
                    return False
        except Exception as e:
            logger.error(f"Failed to reset migration flag for {migration_type}: {e}")
            return False
    
    def list_migration_flags(self) -> List[str]:
        """List all migration flags from PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT migration_type FROM wiregate_migrations
                """)
                return [row[0] for row in cursor.fetchall()]
        except Exception as e:
            logger.error(f"Failed to list migration flags: {e}")
            return []
    
    def dump_table(self, table_name: str) -> List[str]:
        """Dump table data as SQL INSERT statements (for compatibility)"""
        try:
            records = self.get_all_records(table_name)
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
    
    def import_sql_statements(self, sql_statements: List[str]) -> bool:
        """Import SQL statements into PostgreSQL"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                for sql in sql_statements:
                    if sql.strip().startswith('INSERT INTO'):
                        try:
                            cursor.execute(sql)
                        except Exception as e:
                            logger.warning(f"Failed to execute SQL statement: {sql[:100]}... Error: {e}")
                            continue
            
            logger.debug(f"Imported {len(sql_statements)} SQL statements")
            return True
        except Exception as e:
            logger.error(f"Failed to import SQL statements: {e}")
            return False
    
    def create_jobs_table(self) -> bool:
        """Create jobs table in PostgreSQL"""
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
            return self.create_table('PeerJobs', schema)
        except Exception as e:
            logger.error(f"Failed to create jobs table: {e}")
            return False
    
    def create_logs_table(self) -> bool:
        """Create logs table in PostgreSQL"""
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
            return self.create_table('PeerJobLogs', schema)
        except Exception as e:
            logger.error(f"Failed to create logs table: {e}")
            return False
    
    def execute_query(self, query: str, params: tuple = None) -> List[Dict[str, Any]]:
        """Execute a custom query"""
        try:
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute(query, params or ())
                rows = cursor.fetchall()
                # Convert RealDictRow objects to regular dicts
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to execute query: {e}")
            return []
    
    # =========================================================================
    # TLS Pipe Routes Table Methods (for shared TLS pipe server persistence)
    # =========================================================================
    
    def _ensure_tlspipe_routes_table(self) -> bool:
        """Ensure tlspipe_routes table exists for shared TLS pipe persistence"""
        try:
            # Check if table exists and has proper primary key
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT EXISTS (
                        SELECT FROM information_schema.tables 
                        WHERE table_name = 'tlspipe_routes'
                    )
                """)
                table_exists = cursor.fetchone()[0]
                
                if table_exists:
                    # Check if primary key constraint exists
                    cursor.execute("""
                        SELECT EXISTS (
                            SELECT FROM information_schema.table_constraints 
                            WHERE table_name = 'tlspipe_routes' 
                            AND constraint_type = 'PRIMARY KEY'
                        )
                    """)
                    has_pk = cursor.fetchone()[0]
                    
                    if not has_pk:
                        # Drop and recreate table with proper constraint
                        logger.info("Recreating tlspipe_routes table with proper primary key")
                        cursor.execute("DROP TABLE IF EXISTS tlspipe_routes")
                        self.postgres_conn.commit()
                        table_exists = False
                
                if not table_exists:
                    # Create table with proper schema
                    cursor.execute("""
                        CREATE TABLE tlspipe_routes (
                            config_name VARCHAR PRIMARY KEY,
                            password_encrypted TEXT NOT NULL,
                            wireguard_port INTEGER NOT NULL,
                            tls_server_name TEXT,
                            enabled INTEGER DEFAULT 1,
                            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                            updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                        )
                    """)
                    self.postgres_conn.commit()
                    logger.info("Created tlspipe_routes table")
                
                return True
        except Exception as e:
            logger.error(f"Failed to ensure tlspipe_routes table: {e}")
            try:
                self.postgres_conn.rollback()
            except:
                pass
            return False
    
    def save_tlspipe_route(self, config_name: str, password_encrypted: str, 
                           wireguard_port: int, tls_server_name: str = None) -> bool:
        """Save or update a TLS pipe route"""
        try:
            self._ensure_tlspipe_routes_table()
            
            # Upsert: insert or update on conflict
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    INSERT INTO tlspipe_routes 
                    (config_name, password_encrypted, wireguard_port, tls_server_name, enabled, updated_at)
                    VALUES (%s, %s, %s, %s, 1, CURRENT_TIMESTAMP)
                    ON CONFLICT (config_name) DO UPDATE SET
                        password_encrypted = EXCLUDED.password_encrypted,
                        wireguard_port = EXCLUDED.wireguard_port,
                        tls_server_name = EXCLUDED.tls_server_name,
                        enabled = 1,
                        updated_at = CURRENT_TIMESTAMP
                """, (config_name, password_encrypted, wireguard_port, tls_server_name))
                self.postgres_conn.commit()
            logger.debug(f"Saved TLS pipe route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to save TLS pipe route: {e}")
            self.postgres_conn.rollback()
            return False
    
    def get_tlspipe_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a TLS pipe route by config name"""
        try:
            self._ensure_tlspipe_routes_table()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
                    FROM tlspipe_routes WHERE config_name = %s
                """, (config_name,))
                result = cursor.fetchone()
                return dict(result) if result else None
        except Exception as e:
            logger.error(f"Failed to get TLS pipe route: {e}")
            return None
    
    def get_all_tlspipe_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled TLS pipe routes"""
        try:
            self._ensure_tlspipe_routes_table()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
                    FROM tlspipe_routes WHERE enabled = 1
                """)
                rows = cursor.fetchall()
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all TLS pipe routes: {e}")
            return []
    
    def delete_tlspipe_route(self, config_name: str) -> bool:
        """Delete a TLS pipe route"""
        try:
            self._ensure_tlspipe_routes_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("DELETE FROM tlspipe_routes WHERE config_name = %s", (config_name,))
                self.postgres_conn.commit()
            logger.debug(f"Deleted TLS pipe route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to delete TLS pipe route: {e}")
            self.postgres_conn.rollback()
            return False
    
    # =========================================================================
    # WgTcpTunnel Routes Table Methods (for wg-tcp-tunnel server persistence)
    # =========================================================================
    
    def _ensure_wgtcptunnel_routes_table(self) -> bool:
        """Ensure wgtcptunnel_routes table exists for TCP tunnel persistence"""
        try:
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    SELECT EXISTS (
                        SELECT FROM information_schema.tables 
                        WHERE table_name = 'wgtcptunnel_routes'
                    )
                """)
                table_exists = cursor.fetchone()[0]
                
                if not table_exists:
                    # Create table with proper schema including TLS columns
                    cursor.execute("""
                        CREATE TABLE wgtcptunnel_routes (
                            config_name VARCHAR PRIMARY KEY,
                            tcp_port INTEGER NOT NULL,
                            wireguard_port INTEGER NOT NULL,
                            use_websocket INTEGER DEFAULT 0,
                            max_connections INTEGER,
                            max_queue_size INTEGER,
                            use_tls INTEGER DEFAULT 0,
                            tls_cert_path VARCHAR,
                            tls_key_path VARCHAR,
                            tls_ca_path VARCHAR,
                            enabled INTEGER DEFAULT 1,
                            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                            updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                        )
                    """)
                    self.postgres_conn.commit()
                    logger.info("Created wgtcptunnel_routes table")
                else:
                    # Add TLS columns if they don't exist (migration for existing tables)
                    for column, col_type in [
                        ('use_tls', 'INTEGER DEFAULT 0'),
                        ('tls_cert_path', 'VARCHAR'),
                        ('tls_key_path', 'VARCHAR'),
                        ('tls_ca_path', 'VARCHAR')
                    ]:
                        try:
                            cursor.execute(f"""
                                ALTER TABLE wgtcptunnel_routes ADD COLUMN IF NOT EXISTS {column} {col_type}
                            """)
                        except:
                            pass
                    self.postgres_conn.commit()
                
                return True
        except Exception as e:
            logger.error(f"Failed to ensure wgtcptunnel_routes table: {e}")
            try:
                self.postgres_conn.rollback()
            except:
                pass
            return False
    
    def save_wgtcptunnel_route(self, config_name: str, tcp_port: int, 
                                wireguard_port: int, use_websocket: bool = False,
                                max_connections: int = None, max_queue_size: int = None,
                                use_tls: bool = False, tls_cert_path: str = None,
                                tls_key_path: str = None, tls_ca_path: str = None) -> bool:
        """Save or update a wg-tcp-tunnel route"""
        try:
            self._ensure_wgtcptunnel_routes_table()
            
            # Upsert: insert or update on conflict
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("""
                    INSERT INTO wgtcptunnel_routes 
                    (config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
                     use_tls, tls_cert_path, tls_key_path, tls_ca_path, enabled, updated_at)
                    VALUES (%s, %s, %s, %s, %s, %s, %s, %s, %s, %s, 1, CURRENT_TIMESTAMP)
                    ON CONFLICT (config_name) DO UPDATE SET
                        tcp_port = EXCLUDED.tcp_port,
                        wireguard_port = EXCLUDED.wireguard_port,
                        use_websocket = EXCLUDED.use_websocket,
                        max_connections = EXCLUDED.max_connections,
                        max_queue_size = EXCLUDED.max_queue_size,
                        use_tls = EXCLUDED.use_tls,
                        tls_cert_path = EXCLUDED.tls_cert_path,
                        tls_key_path = EXCLUDED.tls_key_path,
                        tls_ca_path = EXCLUDED.tls_ca_path,
                        enabled = 1,
                        updated_at = CURRENT_TIMESTAMP
                """, (config_name, tcp_port, wireguard_port, 1 if use_websocket else 0, max_connections, max_queue_size,
                      1 if use_tls else 0, tls_cert_path, tls_key_path, tls_ca_path))
                self.postgres_conn.commit()
            logger.debug(f"Saved wg-tcp-tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to save wg-tcp-tunnel route: {e}")
            self.postgres_conn.rollback()
            return False
    
    def get_wgtcptunnel_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a wg-tcp-tunnel route by config name"""
        try:
            self._ensure_wgtcptunnel_routes_table()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
                           use_tls, tls_cert_path, tls_key_path, tls_ca_path, enabled
                    FROM wgtcptunnel_routes WHERE config_name = %s
                """, (config_name,))
                result = cursor.fetchone()
                return dict(result) if result else None
        except Exception as e:
            logger.error(f"Failed to get wg-tcp-tunnel route: {e}")
            return None
    
    def get_all_wgtcptunnel_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled wg-tcp-tunnel routes"""
        try:
            self._ensure_wgtcptunnel_routes_table()
            with self.postgres_conn.cursor(cursor_factory=psycopg2.extras.RealDictCursor) as cursor:
                cursor.execute("""
                    SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
                           use_tls, tls_cert_path, tls_key_path, tls_ca_path, enabled
                    FROM wgtcptunnel_routes WHERE enabled = 1
                """)
                rows = cursor.fetchall()
                return [dict(row) for row in rows]
        except Exception as e:
            logger.error(f"Failed to get all wg-tcp-tunnel routes: {e}")
            return []
    
    def delete_wgtcptunnel_route(self, config_name: str) -> bool:
        """Delete a wg-tcp-tunnel route"""
        try:
            self._ensure_wgtcptunnel_routes_table()
            self._ensure_postgres_conn()
            with self.postgres_conn.cursor() as cursor:
                cursor.execute("DELETE FROM wgtcptunnel_routes WHERE config_name = %s", (config_name,))
                self.postgres_conn.commit()
            logger.debug(f"Deleted wg-tcp-tunnel route for {config_name}")
            return True
        except Exception as e:
            logger.error(f"Failed to delete wg-tcp-tunnel route: {e}")
            self.postgres_conn.rollback()
            return False
    
    def close(self):
        """Close the database connection"""
        if self.postgres_conn:
            self.postgres_conn.close()
            logger.info("PostgreSQL database connection closed")
        if hasattr(self, 'redis_client') and self.redis_client:
            self.redis_client.close()
            logger.info("Redis connection closed")

class NoOpManager:
    """Stub returned when the real DatabaseManager cannot be created.

    Every attribute access returns a callable that produces a safe default
    (empty list, None, True, etc.) so callers don't crash — but all DB
    operations silently do nothing.  ``get_redis_manager()`` checks for
    this type and re-attempts a real connection on the next call.
    """
    def __getattr__(self, name):
        if name in ['get_restricted_peers', 'get_peers', 'get_all_records']:
            return lambda *args, **kwargs: []
        elif name in ['search_peer', 'get_peer']:
            return lambda *args, **kwargs: None
        elif name in ['insert_peer', 'update_peer', 'delete_peer',
                       'create_database', 'drop_database', 'migrate_database']:
            return lambda *args, **kwargs: True
        elif name == 'postgres_conn':
            raise AttributeError(
                f"'{self.__class__.__name__}' has no attribute 'postgres_conn' "
                "(database manager initialization failed)"
            )
        else:
            return lambda *args, **kwargs: None
