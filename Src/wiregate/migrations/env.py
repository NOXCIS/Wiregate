"""Alembic environment for Wiregate.

The database URL is resolved from ``wiregate.modules.Config`` (the same module
the application reads) so migrations always target the exact backend the app
uses:

* ``DASHBOARD_TYPE=simple`` -> SQLite at ``<cwd>/db/wgdashboard.db`` (the path
  the sync/async SQLite managers use).
* ``DASHBOARD_TYPE=scale``  -> PostgreSQL via the ``POSTGRES_*`` settings.

An explicit override may be supplied via the ``WIREGATE_ALEMBIC_URL``
environment variable (useful for one-off/offline runs).

Migrations are intentionally hand-written and backend-portable: this project
uses raw SQL with dynamically-named per-configuration tables, so autogenerate
against ORM metadata is not used. ``target_metadata`` is therefore ``None``.
"""
import os
import sys
from logging.config import fileConfig

from alembic import context
from sqlalchemy import engine_from_config, pool

# Alembic Config object, providing access to the values within alembic.ini.
config = context.config

if config.config_file_name is not None:
    fileConfig(config.config_file_name)

# No ORM models: migrations are hand-written. Autogenerate is not supported.
target_metadata = None


def _sqlite_url() -> str:
    """Build the SQLite URL using the same on-disk path as the DB managers."""
    from wiregate.modules.Config import DB_PATH

    db_path = os.path.join(DB_PATH, "wgdashboard.db")
    os.makedirs(os.path.dirname(db_path), exist_ok=True)
    return f"sqlite:///{db_path}"


def _postgres_url() -> str:
    from wiregate.modules.Config import (
        postgres_host,
        postgres_port,
        postgres_db,
        postgres_user,
        postgres_password,
        postgres_ssl_mode,
    )
    from urllib.parse import quote_plus

    user = quote_plus(str(postgres_user))
    password = quote_plus(str(postgres_password))
    url = (
        f"postgresql+psycopg2://{user}:{password}"
        f"@{postgres_host}:{postgres_port}/{postgres_db}"
    )
    if postgres_ssl_mode:
        url += f"?sslmode={postgres_ssl_mode}"
    return url


def get_database_url() -> str:
    override = os.environ.get("WIREGATE_ALEMBIC_URL")
    if override:
        return override

    from wiregate.modules.Config import DASHBOARD_TYPE

    if str(DASHBOARD_TYPE).lower() == "scale":
        return _postgres_url()
    return _sqlite_url()


def _is_sqlite(url: str) -> bool:
    return url.startswith("sqlite")


def run_migrations_offline() -> None:
    """Run migrations in 'offline' mode (emit SQL without a DBAPI connection)."""
    url = get_database_url()
    context.configure(
        url=url,
        target_metadata=target_metadata,
        literal_binds=True,
        dialect_opts={"paramstyle": "named"},
        render_as_batch=_is_sqlite(url),
        compare_type=True,
    )

    with context.begin_transaction():
        context.run_migrations()


def run_migrations_online() -> None:
    """Run migrations in 'online' mode against a live connection."""
    url = get_database_url()
    configuration = config.get_section(config.config_ini_section) or {}
    configuration["sqlalchemy.url"] = url

    connectable = engine_from_config(
        configuration,
        prefix="sqlalchemy.",
        poolclass=pool.NullPool,
    )

    with connectable.connect() as connection:
        context.configure(
            connection=connection,
            target_metadata=target_metadata,
            # render_as_batch lets future ALTER TABLE migrations work on SQLite,
            # which otherwise lacks full ALTER support.
            render_as_batch=_is_sqlite(url),
            compare_type=True,
        )

        with context.begin_transaction():
            context.run_migrations()

    connectable.dispose()


# Ensure the package root (Src/) is importable so `wiregate.modules.Config`
# resolves when Alembic is invoked from the Src/ directory.
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))

if context.is_offline_mode():
    run_migrations_offline()
else:
    run_migrations_online()
