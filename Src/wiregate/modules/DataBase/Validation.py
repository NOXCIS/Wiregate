"""Database identifier validation, serialisation helpers, and the shared
DatabaseError exception.

Extracted verbatim from DataBaseManager.py as the first step of splitting that
module into a package. These helpers guard against SQL injection when
table/column names are interpolated into dynamically-built SQL, and provide
shared serialise/deserialise routines used by every DB backend.
DataBaseManager re-imports everything here, so existing
``from ...DataBaseManager import validate_table_name`` / ``DatabaseError`` etc.
continue to work unchanged.
"""

from abc import ABC, abstractmethod
import json
import re
from datetime import datetime
from typing import Any, Dict, List, Optional

# ============================================================================
# Security: Table Name Validation
# ============================================================================

# System tables that are always allowed
SYSTEM_TABLES = frozenset({
    "PeerJobs", "PeerJobLogs", "brute_force_attempts",
    "tlspipe_routes", "wgtcptunnel_routes", "wiregate_migrations"
})

# Pattern for valid table names: starts with letter, alphanumeric + underscore
TABLE_NAME_PATTERN = re.compile(r'^[A-Za-z][A-Za-z0-9_]*$')

# Maximum table name length
MAX_TABLE_NAME_LENGTH = 128


class DatabaseError(Exception):
    """Exception raised for database operation failures"""
    pass


def validate_table_name(table_name: str) -> str:
    """
    Validate table name to prevent SQL injection.
    
    Valid table names:
    - System tables (PeerJobs, tlspipe_routes, etc.)
    - Configuration names (ADMINS, GUESTS, etc.)
    - Derived tables (ADMINS_transfer, ADMINS_deleted, etc.)
    
    Args:
        table_name: The table name to validate
        
    Returns:
        The validated table name
        
    Raises:
        ValueError: If the table name is invalid
    """
    if not table_name:
        raise ValueError("Table name cannot be empty")
    
    # Check if it's a known system table
    if table_name in SYSTEM_TABLES:
        return table_name
    
    # Validate format: must start with letter, alphanumeric + underscore only
    if not TABLE_NAME_PATTERN.match(table_name):
        raise ValueError(f"Invalid table name format: {table_name}")
    
    # Check length limit
    if len(table_name) > MAX_TABLE_NAME_LENGTH:
        raise ValueError(f"Table name too long (max {MAX_TABLE_NAME_LENGTH}): {table_name}")
    
    return table_name


COLUMN_NAME_PATTERN = re.compile(r'^[A-Za-z_][A-Za-z0-9_]*$')
MAX_COLUMN_NAME_LENGTH = 128

def validate_column_name(column_name: str) -> str:
    """Validate a column name to prevent SQL injection in dynamic WHERE clauses."""
    if not column_name:
        raise ValueError("Column name cannot be empty")
    if not COLUMN_NAME_PATTERN.match(column_name):
        raise ValueError(f"Invalid column name format: {column_name}")
    if len(column_name) > MAX_COLUMN_NAME_LENGTH:
        raise ValueError(f"Column name too long (max {MAX_COLUMN_NAME_LENGTH}): {column_name}")
    return column_name


# ---------------------------------------------------------------------------
# Shared serialise / deserialise helpers (used by every DB backend)
# ---------------------------------------------------------------------------
# These were identical method bodies in SQLiteDatabaseManager,
# DatabaseManager, AsyncSQLiteDatabaseManager, and AsyncDatabaseManager.
# Extracted here so there is a single source of truth.

# Columns stored as TIMESTAMP in PostgreSQL (asyncpg requires datetime objects).
TIMESTAMP_FIELDS = frozenset({
    "CreationDate", "ExpireDate", "LogDate", "CreatedAt", "ExpiredAt",
    "SharedDate", "locked_until", "last_attempt", "updated_at", "created_at",
})

_TIMESTAMP_FORMATS = (
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%d",
)


def db_parse_timestamp(value: Any) -> Any:
    """Parse a wiregate timestamp string into a datetime for PostgreSQL."""
    if value is None or isinstance(value, datetime):
        return value
    if not isinstance(value, str):
        return value
    text = value.strip()
    if not text:
        return value
    for fmt in _TIMESTAMP_FORMATS:
        try:
            return datetime.strptime(text, fmt)
        except ValueError:
            continue
    return value


def db_serialize_data(data: Dict[str, Any]) -> Dict[str, Any]:
    """Serialize data for database storage (convert lists to JSON strings)."""
    serialized = data.copy()
    for field in TIMESTAMP_FIELDS:
        if field in serialized:
            serialized[field] = db_parse_timestamp(serialized[field])
    if "traffic" in serialized and isinstance(serialized["traffic"], list):
        serialized["traffic"] = json.dumps(serialized["traffic"])
    return serialized


def db_coerce_query_params(params: tuple) -> tuple:
    """Coerce timestamp-like strings in raw SQL parameter tuples."""
    if not params:
        return params
    return tuple(db_parse_timestamp(value) for value in params)


def db_deserialize_data(data: Dict[str, Any]) -> Dict[str, Any]:
    """Deserialize data from database (convert JSON strings back to lists)."""
    deserialized = data.copy()
    if "traffic" in deserialized and isinstance(deserialized["traffic"], str):
        try:
            deserialized["traffic"] = json.loads(deserialized["traffic"])
        except (json.JSONDecodeError, TypeError):
            deserialized["traffic"] = []
    return deserialized


# ============================================================================
# Shared database manager interface (documentation, not runtime enforcement)
# ============================================================================
# SQLiteDatabaseManager and AsyncDatabaseManager implement these core
# CRUD operations as async methods.  This ABC documents the shared *shape*.


class DatabaseManagerInterface(ABC):
    """Abstract base documenting the shared async CRUD contract.

    After the DB module consolidation, all app-facing database operations
    are **async**.  Sync access is limited to ``Migrations.py`` via
    ``PostgresSync.PostgresSyncMigrator``.

    Concrete implementations:
    - ``SQLiteDatabaseManager`` (async, aiosqlite) — simple mode
    - ``AsyncDatabaseManager`` (async, asyncpg + redis.asyncio) — scale mode

    This class is purely documentary; no runtime ``isinstance`` checks
    are performed against it.
    """

    # -- Core CRUD ---------------------------------------------------------

    @abstractmethod
    async def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        """Create a table with the given column-name → type mapping."""
        ...

    @abstractmethod
    async def insert_record(self, table_name: str, record_id: str,
                             data: Dict[str, Any], key_column: str = "id") -> bool:
        """Insert (or upsert) a single record keyed by ``key_column``."""
        ...

    @abstractmethod
    async def update_record(self, table_name: str, record_id: str,
                             data: Dict[str, Any], key_column: str = "id") -> bool:
        """Update fields of an existing record keyed by ``key_column``."""
        ...

    @abstractmethod
    async def get_record(self, table_name: str,
                          record_id: str, key_column: str = "id") -> Optional[Dict[str, Any]]:
        """Return a single record by ``key_column``, or None."""
        ...

    @abstractmethod
    async def get_all_records(self, table_name: str) -> List[Dict[str, Any]]:
        """Return every record in the table."""
        ...

    @abstractmethod
    async def delete_record(self, table_name: str, record_id: str, key_column: str = "id") -> bool:
        """Delete a record by ``key_column``.  Returns True when a row was removed."""
        ...

    # -- Table management ---------------------------------------------------

    @abstractmethod
    async def table_exists(self, table_name: str) -> bool:
        """Return True if the named table exists."""
        ...

    @abstractmethod
    async def drop_table(self, table_name: str) -> bool:
        """Drop a table (cascade)."""
        ...

    @abstractmethod
    async def get_all_keys(self) -> List[str]:
        """Return all wiregate table names."""
        ...

    @abstractmethod
    async def get_table_keys(self, table_name: str) -> List[str]:
        """Return all record IDs in a table."""
        ...

    @abstractmethod
    async def delete_keys(self, keys: List[str]) -> int:
        """Delete multiple tables."""
        ...

    @abstractmethod
    async def execute_query(self, query: str, params: tuple = None) -> List[Dict[str, Any]]:
        """Execute a raw query and return rows as dicts."""
        ...

    @abstractmethod
    async def search_records(self, table_name: str, conditions: Dict[str, Any]) -> List[Dict[str, Any]]:
        """Search records by equality conditions."""
        ...

    # -- Dump / import ------------------------------------------------------

    @abstractmethod
    async def dump_table(self, table_name: str) -> List[str]:
        """Dump table data as SQL INSERT statements."""
        ...

    @abstractmethod
    async def import_sql_statements(self, sql_statements: List[str]) -> bool:
        """Import SQL statements into the database."""
        ...

    # -- Jobs tables --------------------------------------------------------

    @abstractmethod
    async def create_jobs_table(self) -> bool:
        """Ensure the PeerJobs table exists."""
        ...

    @abstractmethod
    async def create_logs_table(self) -> bool:
        """Ensure the PeerJobLogs table exists."""
        ...

    # -- Brute force --------------------------------------------------------

    @abstractmethod
    async def get_brute_force_attempts(self, identifier: str) -> Dict[str, Any]:
        """Return brute-force state for an identifier."""
        ...

    @abstractmethod
    async def record_brute_force_attempt(self, identifier: str, max_attempts: int, lockout_time: int) -> bool:
        """Record a failed attempt; lock out if threshold reached."""
        ...

    @abstractmethod
    async def clear_brute_force_attempts(self, identifier: str) -> bool:
        """Clear brute-force state on successful authentication."""
        ...

    @abstractmethod
    async def cleanup_expired_brute_force(self) -> int:
        """Delete expired lockout records."""
        ...

    # -- TLS pipe routes ----------------------------------------------------

    @abstractmethod
    async def save_tlspipe_route(self, config_name: str, password_encrypted: str,
                                  wireguard_port: int, tls_server_name: str = None) -> bool:
        """Save or update a TLS pipe route."""
        ...

    @abstractmethod
    async def get_tlspipe_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a TLS pipe route by config name."""
        ...

    @abstractmethod
    async def get_all_tlspipe_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled TLS pipe routes."""
        ...

    @abstractmethod
    async def delete_tlspipe_route(self, config_name: str) -> bool:
        """Delete a TLS pipe route."""
        ...

    # -- WgTcpTunnel routes -------------------------------------------------

    @abstractmethod
    async def save_wgtcptunnel_route(self, config_name: str, tcp_port: int,
                                      wireguard_port: int, use_websocket: bool = False,
                                      max_connections: int = None, max_queue_size: int = None,
                                      use_tls: bool = False, tls_cert_path: str = None,
                                      tls_key_path: str = None, tls_ca_path: str = None) -> bool:
        """Save or update a wg-tcp-tunnel route."""
        ...

    @abstractmethod
    async def get_wgtcptunnel_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Get a wg-tcp-tunnel route by config name."""
        ...

    @abstractmethod
    async def get_all_wgtcptunnel_routes(self) -> List[Dict[str, Any]]:
        """Get all enabled wg-tcp-tunnel routes."""
        ...

    @abstractmethod
    async def delete_wgtcptunnel_route(self, config_name: str) -> bool:
        """Delete a wg-tcp-tunnel route."""
        ...

    # -- Lifecycle ----------------------------------------------------------

    @abstractmethod
    async def close(self):
        """Release the underlying connection(s)."""
        ...
