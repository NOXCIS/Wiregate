"""baseline: fixed/global tables

Creates the fixed (non per-configuration) tables that Wiregate relies on:
PeerJobs, PeerJobLogs, brute_force_attempts, tlspipe_routes,
wgtcptunnel_routes, DashboardAPIKeys, PeerShareLinks.

This baseline is intentionally idempotent. Existing deployments already have
these tables (created by the application's create-if-not-exists paths), so the
DDL uses ``CREATE TABLE IF NOT EXISTS`` and a single ``alembic upgrade head``
is a no-op on existing databases while still recording the revision in
``alembic_version``. Fresh deployments get the tables created here, and the
application's own create-if-not-exists calls then become no-ops.

Identifier casing mirrors the application exactly so the same physical tables
are referenced on PostgreSQL (which folds unquoted identifiers to lowercase):

* PeerJobs / PeerJobLogs / brute_force_attempts / tlspipe_routes /
  wgtcptunnel_routes are created by the managers' quoting ``create_table()``,
  so mixed-case columns are double-quoted here to preserve case.
* DashboardAPIKeys / PeerShareLinks are created by raw, unquoted SQL in the
  application, so they are emitted unquoted here (folding to lowercase on
  PostgreSQL, case-insensitive on SQLite).

Types (VARCHAR, TEXT, INTEGER, TIMESTAMP, BOOLEAN, DEFAULT CURRENT_TIMESTAMP)
are valid on both SQLite and PostgreSQL, matching the DDL the application
already executes on both backends.

Revision ID: 0001_baseline_fixed_tables
Revises:
Create Date: 2026-06-04

"""
from alembic import op


# revision identifiers, used by Alembic.
revision = "0001_baseline_fixed_tables"
down_revision = None
branch_labels = None
depends_on = None


# Quoted mixed-case identifiers -> created by the managers' quoting create_table()
_QUOTED_TABLES = {
    "PeerJobs": """
        CREATE TABLE IF NOT EXISTS "PeerJobs" (
            "id" VARCHAR PRIMARY KEY,
            "JobID" VARCHAR UNIQUE NOT NULL,
            "Configuration" TEXT NOT NULL,
            "Peer" TEXT NOT NULL,
            "Field" TEXT,
            "Operator" TEXT,
            "Value" TEXT,
            "CreationDate" TIMESTAMP,
            "ExpireDate" TIMESTAMP,
            "Action" TEXT,
            "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
    "PeerJobLogs": """
        CREATE TABLE IF NOT EXISTS "PeerJobLogs" (
            "id" VARCHAR PRIMARY KEY,
            "LogID" VARCHAR UNIQUE NOT NULL,
            "JobID" VARCHAR NOT NULL,
            "LogDate" TIMESTAMP,
            "Status" BOOLEAN,
            "Message" TEXT,
            "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
    "brute_force_attempts": """
        CREATE TABLE IF NOT EXISTS "brute_force_attempts" (
            "identifier" VARCHAR PRIMARY KEY,
            "attempts" INTEGER DEFAULT 0,
            "locked_until" TIMESTAMP,
            "last_attempt" TIMESTAMP,
            "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
    "tlspipe_routes": """
        CREATE TABLE IF NOT EXISTS "tlspipe_routes" (
            "config_name" VARCHAR PRIMARY KEY,
            "password_encrypted" TEXT NOT NULL,
            "wireguard_port" INTEGER NOT NULL,
            "tls_server_name" TEXT,
            "enabled" INTEGER DEFAULT 1,
            "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
    "wgtcptunnel_routes": """
        CREATE TABLE IF NOT EXISTS "wgtcptunnel_routes" (
            "config_name" VARCHAR PRIMARY KEY,
            "tcp_port" INTEGER NOT NULL,
            "wireguard_port" INTEGER NOT NULL,
            "use_websocket" INTEGER DEFAULT 0,
            "max_connections" INTEGER,
            "max_queue_size" INTEGER,
            "use_tls" INTEGER DEFAULT 0,
            "tls_cert_path" VARCHAR,
            "tls_key_path" VARCHAR,
            "tls_ca_path" VARCHAR,
            "enabled" INTEGER DEFAULT 1,
            "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
}

# Unquoted identifiers -> created by raw unquoted SQL in the application
# (fold to lowercase on PostgreSQL).
_UNQUOTED_TABLES = {
    "DashboardAPIKeys": """
        CREATE TABLE IF NOT EXISTS DashboardAPIKeys (
            KeyId VARCHAR(16) NOT NULL PRIMARY KEY,
            KeyHash VARCHAR(72) NOT NULL,
            CreatedAt TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            ExpiredAt TIMESTAMP
        )
    """,
    "PeerShareLinks": """
        CREATE TABLE IF NOT EXISTS PeerShareLinks (
            ShareID VARCHAR NOT NULL PRIMARY KEY,
            Configuration VARCHAR NOT NULL,
            Peer VARCHAR NOT NULL,
            ExpireDate TIMESTAMP,
            SharedDate TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
    """,
}


def upgrade() -> None:
    for ddl in _QUOTED_TABLES.values():
        op.execute(ddl)
    for ddl in _UNQUOTED_TABLES.values():
        op.execute(ddl)


def downgrade() -> None:
    # Drop in dependency-free order. IF EXISTS keeps the downgrade safe on
    # partially-provisioned databases.
    for name in _UNQUOTED_TABLES:
        op.execute(f"DROP TABLE IF EXISTS {name}")
    for name in _QUOTED_TABLES:
        op.execute(f'DROP TABLE IF EXISTS "{name}"')
