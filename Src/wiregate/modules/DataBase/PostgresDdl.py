"""Shared Postgres DDL and schema helpers.

Extracted from the sync PostgresSync module and async SqliteManager
so that both backends share the same table definitions without duplication.

Each function returns the SQL strings / schema dicts that every backend
can use (asyncpg, psycopg2, aiosqlite) — they are pure-data helpers with
no database connections.
"""

from typing import Dict, Any


# =========================================================================
# brute_force_attempts table
# =========================================================================

BRUTE_FORCE_TABLE_NAME = "brute_force_attempts"

BRUTE_FORCE_SCHEMA: Dict[str, str] = {
    "identifier": "VARCHAR PRIMARY KEY",
    "attempts": "INTEGER DEFAULT 0",
    "locked_until": "TIMESTAMP",
    "last_attempt": "TIMESTAMP",
    "updated_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}

BRUTE_FORCE_CREATE_SQL = """
CREATE TABLE IF NOT EXISTS brute_force_attempts (
    identifier VARCHAR(255) PRIMARY KEY,
    attempts INTEGER DEFAULT 0,
    locked_until TIMESTAMP,
    last_attempt TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
)
"""

BRUTE_FORCE_GET_SQL = """
SELECT attempts, locked_until, last_attempt
FROM brute_force_attempts
WHERE identifier = $1
"""

BRUTE_FORCE_UPSERT_SQL = """
INSERT INTO brute_force_attempts (identifier, attempts, last_attempt)
VALUES ($1, $2, CURRENT_TIMESTAMP)
ON CONFLICT (identifier) DO UPDATE SET
    attempts = EXCLUDED.attempts,
    last_attempt = EXCLUDED.last_attempt,
    updated_at = CURRENT_TIMESTAMP
"""

BRUTE_FORCE_SET_LOCKOUT_SQL = """
UPDATE brute_force_attempts
SET locked_until = CURRENT_TIMESTAMP + INTERVAL '1 second' * $1
WHERE identifier = $2
"""

BRUTE_FORCE_DELETE_SQL = """
DELETE FROM brute_force_attempts WHERE identifier = $1
"""

BRUTE_FORCE_CLEANUP_SQL = """
DELETE FROM brute_force_attempts
WHERE locked_until IS NOT NULL AND locked_until < CURRENT_TIMESTAMP
"""


# =========================================================================
# PeerJobs table
# =========================================================================

PEER_JOBS_TABLE_NAME = "PeerJobs"

PEER_JOBS_SCHEMA: Dict[str, str] = {
    "id": "VARCHAR PRIMARY KEY",
    "JobID": "VARCHAR UNIQUE NOT NULL",
    "Configuration": "TEXT NOT NULL",
    "Peer": "TEXT NOT NULL",
    "Field": "TEXT",
    "Operator": "TEXT",
    "Value": "TEXT",
    "CreationDate": "TIMESTAMP",
    "ExpireDate": "TIMESTAMP",
    "Action": "TEXT",
    "created_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}


# =========================================================================
# PeerJobLogs table
# =========================================================================

PEER_JOB_LOGS_TABLE_NAME = "PeerJobLogs"

PEER_JOB_LOGS_SCHEMA: Dict[str, str] = {
    "id": "VARCHAR PRIMARY KEY",
    "LogID": "VARCHAR UNIQUE NOT NULL",
    "JobID": "VARCHAR NOT NULL",
    "LogDate": "TIMESTAMP",
    "Status": "BOOLEAN",
    "Message": "TEXT",
    "created_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}


# =========================================================================
# tlspipe_routes table
# =========================================================================

TLSPIPE_ROUTES_TABLE_NAME = "tlspipe_routes"

TLSPIPE_ROUTES_SCHEMA: Dict[str, str] = {
    "config_name": "VARCHAR PRIMARY KEY",
    "password_encrypted": "TEXT NOT NULL",
    "wireguard_port": "INTEGER NOT NULL",
    "tls_server_name": "TEXT",
    "enabled": "INTEGER DEFAULT 1",
    "created_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
    "updated_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}

TLSPIPE_ROUTES_CREATE_SQL = """
CREATE TABLE IF NOT EXISTS tlspipe_routes (
    config_name VARCHAR PRIMARY KEY,
    password_encrypted TEXT NOT NULL,
    wireguard_port INTEGER NOT NULL,
    tls_server_name TEXT,
    enabled INTEGER DEFAULT 1,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
)
"""

TLSPIPE_ROUTES_UPSERT_SQL = """
INSERT INTO tlspipe_routes
(config_name, password_encrypted, wireguard_port, tls_server_name, enabled, updated_at)
VALUES ($1, $2, $3, $4, 1, CURRENT_TIMESTAMP)
ON CONFLICT (config_name) DO UPDATE SET
    password_encrypted = EXCLUDED.password_encrypted,
    wireguard_port = EXCLUDED.wireguard_port,
    tls_server_name = EXCLUDED.tls_server_name,
    enabled = 1,
    updated_at = CURRENT_TIMESTAMP
"""

TLSPIPE_ROUTES_GET_SQL = """
SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
FROM tlspipe_routes WHERE config_name = $1
"""

TLSPIPE_ROUTES_GET_ALL_SQL = """
SELECT config_name, password_encrypted, wireguard_port, tls_server_name, enabled
FROM tlspipe_routes WHERE enabled = 1
"""

TLSPIPE_ROUTES_DELETE_SQL = """
DELETE FROM tlspipe_routes WHERE config_name = $1
"""


# =========================================================================
# wgtcptunnel_routes table
# =========================================================================

WGTCPTUNNEL_ROUTES_TABLE_NAME = "wgtcptunnel_routes"

WGTCPTUNNEL_ROUTES_SCHEMA: Dict[str, str] = {
    "config_name": "VARCHAR PRIMARY KEY",
    "tcp_port": "INTEGER NOT NULL",
    "wireguard_port": "INTEGER NOT NULL",
    "use_websocket": "INTEGER DEFAULT 0",
    "max_connections": "INTEGER",
    "max_queue_size": "INTEGER",
    "use_tls": "INTEGER DEFAULT 0",
    "tls_cert_path": "VARCHAR",
    "tls_key_path": "VARCHAR",
    "tls_ca_path": "VARCHAR",
    "bind_address": "VARCHAR DEFAULT '0.0.0.0'",
    "enabled": "INTEGER DEFAULT 1",
    "created_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
    "updated_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}

WGTCPTUNNEL_ROUTES_CREATE_SQL = """
CREATE TABLE IF NOT EXISTS wgtcptunnel_routes (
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
    bind_address VARCHAR DEFAULT '0.0.0.0',
    enabled INTEGER DEFAULT 1,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
)
"""

WGTCPTUNNEL_ROUTES_UPSERT_SQL = """
INSERT INTO wgtcptunnel_routes
(config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
 use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled, updated_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 1, CURRENT_TIMESTAMP)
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
    bind_address = EXCLUDED.bind_address,
    enabled = 1,
    updated_at = CURRENT_TIMESTAMP
"""

WGTCPTUNNEL_ROUTES_GET_SQL = """
SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
       use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled
FROM wgtcptunnel_routes WHERE config_name = $1
"""

WGTCPTUNNEL_ROUTES_GET_ALL_SQL = """
SELECT config_name, tcp_port, wireguard_port, use_websocket, max_connections, max_queue_size,
       use_tls, tls_cert_path, tls_key_path, tls_ca_path, bind_address, enabled
FROM wgtcptunnel_routes WHERE enabled = 1
"""

WGTCPTUNNEL_ROUTES_DELETE_SQL = """
DELETE FROM wgtcptunnel_routes WHERE config_name = $1
"""

WGTCPTUNNEL_TLS_MIGRATIONS = [
    ("use_tls", "INTEGER DEFAULT 0"),
    ("tls_cert_path", "VARCHAR"),
    ("tls_key_path", "VARCHAR"),
    ("tls_ca_path", "VARCHAR"),
    ("bind_address", "VARCHAR DEFAULT '0.0.0.0'"),
]


# =========================================================================
# cloudflare_tunnels table
#
# Maps a wg-tcp-tunnel route (by config_name) to a Cloudflare Zero Trust
# tunnel public hostname. `token_enc` holds the tunnel token encrypted at
# rest (Fernet, key from CF_ENC_KEY) — never the Cloudflare API token, which
# lives only in .env. `managed` is 'api' (dashboard provisions the tunnel via
# the Cloudflare API) or 'token' (operator pre-provisioned a remote-managed
# tunnel and only pasted the token).
# =========================================================================

CLOUDFLARE_TUNNELS_TABLE_NAME = "cloudflare_tunnels"

CLOUDFLARE_TUNNELS_SCHEMA: Dict[str, str] = {
    "config_name": "VARCHAR PRIMARY KEY",
    "tunnel_id": "VARCHAR",
    "tunnel_name": "VARCHAR",
    "zone": "VARCHAR",
    "hostname": "VARCHAR NOT NULL",
    "service_port": "INTEGER NOT NULL",
    "token_enc": "TEXT",
    "managed": "VARCHAR DEFAULT 'api'",
    "service_token_id": "VARCHAR",
    "status": "VARCHAR DEFAULT 'pending'",
    "enabled": "INTEGER DEFAULT 1",
    "created_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
    "updated_at": "TIMESTAMP DEFAULT CURRENT_TIMESTAMP",
}

CLOUDFLARE_TUNNELS_CREATE_SQL = """
CREATE TABLE IF NOT EXISTS cloudflare_tunnels (
    config_name VARCHAR PRIMARY KEY,
    tunnel_id VARCHAR,
    tunnel_name VARCHAR,
    zone VARCHAR,
    hostname VARCHAR NOT NULL,
    service_port INTEGER NOT NULL,
    token_enc TEXT,
    managed VARCHAR DEFAULT 'api',
    service_token_id VARCHAR,
    status VARCHAR DEFAULT 'pending',
    enabled INTEGER DEFAULT 1,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
)
"""

CLOUDFLARE_TUNNELS_UPSERT_SQL = """
INSERT INTO cloudflare_tunnels
(config_name, tunnel_id, tunnel_name, zone, hostname, service_port, token_enc,
 managed, service_token_id, status, enabled, updated_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 1, CURRENT_TIMESTAMP)
ON CONFLICT (config_name) DO UPDATE SET
    tunnel_id = EXCLUDED.tunnel_id,
    tunnel_name = EXCLUDED.tunnel_name,
    zone = EXCLUDED.zone,
    hostname = EXCLUDED.hostname,
    service_port = EXCLUDED.service_port,
    token_enc = EXCLUDED.token_enc,
    managed = EXCLUDED.managed,
    service_token_id = EXCLUDED.service_token_id,
    status = EXCLUDED.status,
    enabled = 1,
    updated_at = CURRENT_TIMESTAMP
"""

CLOUDFLARE_TUNNELS_GET_SQL = """
SELECT config_name, tunnel_id, tunnel_name, zone, hostname, service_port,
       token_enc, managed, service_token_id, status, enabled
FROM cloudflare_tunnels WHERE config_name = $1
"""

CLOUDFLARE_TUNNELS_GET_ALL_SQL = """
SELECT config_name, tunnel_id, tunnel_name, zone, hostname, service_port,
       token_enc, managed, service_token_id, status, enabled
FROM cloudflare_tunnels WHERE enabled = 1
"""

CLOUDFLARE_TUNNELS_DELETE_SQL = """
DELETE FROM cloudflare_tunnels WHERE config_name = $1
"""

CLOUDFLARE_TUNNELS_MIGRATIONS = [
    ("tunnel_id", "VARCHAR"),
    ("tunnel_name", "VARCHAR"),
    ("zone", "VARCHAR"),
    ("token_enc", "TEXT"),
    ("managed", "VARCHAR DEFAULT 'api'"),
    ("service_token_id", "VARCHAR"),
    ("status", "VARCHAR DEFAULT 'pending'"),
]


# =========================================================================
# wiregate_migrations table
# =========================================================================

MIGRATIONS_TABLE_NAME = "wiregate_migrations"

MIGRATIONS_CREATE_SQL = """
CREATE TABLE IF NOT EXISTS wiregate_migrations (
    migration_type VARCHAR PRIMARY KEY,
    completed BOOLEAN NOT NULL DEFAULT FALSE,
    timestamp TIMESTAMP NOT NULL,
    source_path TEXT,
    version VARCHAR NOT NULL DEFAULT '1.0'
)
"""


# =========================================================================
# Helper: table_exists query
# =========================================================================

TABLE_EXISTS_SQL = """
SELECT EXISTS (
    SELECT FROM information_schema.tables
    WHERE table_schema = 'public'
    AND LOWER(table_name) = LOWER($1)
)
"""


# =========================================================================
# Helper: list wiregate_* tables
# =========================================================================

LIST_WIREGATE_TABLES_SQL = """
SELECT table_name
FROM information_schema.tables
WHERE table_schema = 'public'
AND table_name LIKE 'wiregate_%'
"""
