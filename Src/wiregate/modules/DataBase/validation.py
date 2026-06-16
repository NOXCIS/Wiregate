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
from typing import Any, Dict, List, Optional

# ============================================================================
# Security: Table Name Validation
# ============================================================================

# System tables that are always allowed
SYSTEM_TABLES = frozenset({
    "PeerJobs", "PeerJobLogs", "brute_force_attempts", 
    "tlspipe_routes", "wiregate_migrations"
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


def db_serialize_data(data: Dict[str, Any]) -> Dict[str, Any]:
    """Serialize data for database storage (convert lists to JSON strings)."""
    serialized = data.copy()
    if "traffic" in serialized and isinstance(serialized["traffic"], list):
        serialized["traffic"] = json.dumps(serialized["traffic"])
    return serialized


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
# All four concrete managers (SQLiteDatabaseManager, DatabaseManager,
# AsyncSQLiteDatabaseManager, AsyncDatabaseManager) implement these core
# CRUD operations.  The sync managers return plain values while the async
# managers return coroutines — this ABC only documents the shared *shape*.


class DatabaseManagerInterface(ABC):
    """Abstract base documenting the shared CRUD contract.

    Concrete implementations:
    - ``SQLiteDatabaseManager`` (async, aiosqlite) — simple mode
    - ``DatabaseManager`` (sync, psycopg2 + redis) — scale mode
    - ``AsyncDatabaseManager`` (async, asyncpg + redis.asyncio) — scale mode

    This class is purely documentary; no runtime ``isinstance`` checks
    are performed against it.
    """

    @abstractmethod
    def create_table(self, table_name: str, schema: Dict[str, str]) -> bool:
        """Create a table with the given column-name → type mapping."""
        ...

    @abstractmethod
    def insert_record(self, table_name: str, record_id: str,
                      data: Dict[str, Any], key_column: str = "id") -> bool:
        """Insert (or upsert) a single record keyed by ``key_column``."""
        ...

    @abstractmethod
    def update_record(self, table_name: str, record_id: str,
                      data: Dict[str, Any], key_column: str = "id") -> bool:
        """Update fields of an existing record keyed by ``key_column``."""
        ...

    @abstractmethod
    def get_record(self, table_name: str,
                   record_id: str, key_column: str = "id") -> Optional[Dict[str, Any]]:
        """Return a single record by ``key_column``, or None."""
        ...

    @abstractmethod
    def get_all_records(self, table_name: str) -> List[Dict[str, Any]]:
        """Return every record in the table."""
        ...

    @abstractmethod
    def delete_record(self, table_name: str, record_id: str, key_column: str = "id") -> bool:
        """Delete a record by ``key_column``.  Returns True when a row was removed."""
        ...

    @abstractmethod
    def close(self):
        """Release the underlying connection(s)."""
        ...
