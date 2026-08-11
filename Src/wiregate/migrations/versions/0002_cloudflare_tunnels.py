"""add cloudflare_tunnels table

Creates the fixed `cloudflare_tunnels` table that maps wg-tcp-tunnel routes
(by config_name) to Cloudflare Zero Trust public hostnames, plus the
dashboard-managed tunnel credentials (encrypted tunnel token) and status.

Idempotent like the 0001 baseline: `CREATE TABLE IF NOT EXISTS` makes
`alembic upgrade head` a no-op on existing databases, and the application's
own create-if-not-exists path (`_ensure_cloudflare_tunnels_table` in both
database managers) covers fresh `DASHBOARD_TYPE=simple` (SQLite) installs.

All identifiers are lowercase, matching the application DDL in
`PostgresDdl.py` (CLOUDFLARE_TUNNELS_*), so quoted/unquoted emission is
identical on PostgreSQL.

Revision ID: 0002_cloudflare_tunnels
Revises: 0001_baseline_fixed_tables
Create Date: 2026-08-11

"""
from alembic import op
import sqlalchemy as sa

# revision identifiers, used by Alembic.
revision = "0002_cloudflare_tunnels"
down_revision = "0001_baseline_fixed_tables"
branch_labels = None
depends_on = None


CLOUDFLARE_TUNNELS_DDL = """
CREATE TABLE IF NOT EXISTS "cloudflare_tunnels" (
    "config_name" VARCHAR PRIMARY KEY,
    "tunnel_id" VARCHAR,
    "tunnel_name" VARCHAR,
    "zone" VARCHAR,
    "hostname" VARCHAR NOT NULL,
    "service_port" INTEGER NOT NULL,
    "token_enc" TEXT,
    "managed" VARCHAR DEFAULT 'api',
    "service_token_id" VARCHAR,
    "status" VARCHAR DEFAULT 'pending',
    "enabled" INTEGER DEFAULT 1,
    "created_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    "updated_at" TIMESTAMP DEFAULT CURRENT_TIMESTAMP
)
"""


def upgrade() -> None:
    op.execute(CLOUDFLARE_TUNNELS_DDL)
    # wgtcptunnel_routes gains bind_address so Cloudflare-fronted servers can
    # bind 127.0.0.1 (only reachable via the Cloudflare carrier). Existing rows
    # keep 0.0.0.0.
    bind = op.get_bind()
    if bind.dialect.name == "postgresql":
        # PG 9.6+ supports IF NOT EXISTS for ADD COLUMN (idempotent when the
        # application's ensure-table path already added the column).
        op.execute(
            "ALTER TABLE wgtcptunnel_routes "
            "ADD COLUMN IF NOT EXISTS bind_address VARCHAR DEFAULT '0.0.0.0'"
        )
    else:
        # SQLite has no ADD COLUMN IF NOT EXISTS (env.py enables
        # render_as_batch, which recreates the table). Tolerate a pre-existing
        # column the same way the application's ensure-table path does.
        try:
            with op.batch_alter_table("wgtcptunnel_routes") as batch_op:
                batch_op.add_column(
                    sa.Column("bind_address", sa.String(),
                              server_default="0.0.0.0", nullable=False)
                )
        except Exception:
            pass


def downgrade() -> None:
    op.execute('DROP TABLE IF EXISTS "cloudflare_tunnels"')
