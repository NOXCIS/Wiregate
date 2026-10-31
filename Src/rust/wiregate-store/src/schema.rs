// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use sqlx::{AnyPool, Row};

use crate::error::Result;
use crate::records::{self, ColumnKind, TableSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

impl Backend {
    pub fn from_url(url: &str) -> Self {
        if url.starts_with("postgres") {
            Self::Postgres
        } else {
            Self::Sqlite
        }
    }

    pub fn is_sqlite(self) -> bool {
        matches!(self, Self::Sqlite)
    }
}

pub fn type_for(kind: ColumnKind, backend: Backend) -> &'static str {
    match (kind, backend) {
        (ColumnKind::Text, _) => "TEXT",
        (ColumnKind::Integer, _) => "INTEGER",
        (ColumnKind::Real, _) => "REAL",
        (ColumnKind::Bool, Backend::Sqlite) => "INTEGER",
        (ColumnKind::Bool, Backend::Postgres) => "BOOLEAN",
        (ColumnKind::Timestamp, _) => "TIMESTAMP",
    }
}

pub fn table_ident(spec: &TableSpec) -> Result<String> {
    if spec.unquoted {
        records::validate_identifier(&spec.table)?;
        Ok(spec.table.clone())
    } else {
        records::quote_ident(&spec.table)
    }
}

pub fn column_ident(spec: &TableSpec, column: &str) -> Result<String> {
    if spec.unquoted {
        records::validate_identifier(column)?;
        Ok(column.to_string())
    } else {
        records::quote_ident(column)
    }
}

/// SELECT expression that aliases unquoted (lowercase-folded) PostgreSQL
/// columns back to the camel-case names used by the API.
pub fn select_expression(spec: &TableSpec, column: &str, cast_text: bool) -> Result<String> {
    let source = if spec.unquoted {
        let lower = column.to_lowercase();
        records::validate_identifier(&lower)?;
        lower
    } else {
        records::quote_ident(column)?
    };
    let source = if cast_text {
        format!("CAST({source} AS TEXT)")
    } else {
        source
    };
    // SQLite names a CAST expression after the expression itself, so always
    // alias to keep `AnyRow::try_get` lookups working on both backends.
    Ok(format!("{source} AS \"{column}\""))
}

pub fn create_table_sql(spec: &TableSpec, backend: Backend) -> Result<String> {
    let table = table_ident(spec)?;
    let mut columns = Vec::with_capacity(spec.columns.len());
    for column in &spec.columns {
        let ident = column_ident(spec, column.name)?;
        let mut definition = format!("{ident} {}", type_for(column.kind, backend));
        if column.name == spec.key {
            definition.push_str(" PRIMARY KEY");
        }
        columns.push(definition);
    }
    Ok(format!(
        "CREATE TABLE IF NOT EXISTS {table} ({})",
        columns.join(", ")
    ))
}

pub async fn create_table(pool: &AnyPool, spec: &TableSpec, backend: Backend) -> Result<()> {
    let sql = create_table_sql(spec, backend)?;
    sqlx::query::<sqlx::Any>(&sql).execute(pool).await?;
    ensure_columns(pool, spec, backend).await
}

pub async fn ensure_columns(pool: &AnyPool, spec: &TableSpec, backend: Backend) -> Result<()> {
    let table = table_ident(spec)?;
    let existing: Vec<String> = match backend {
        Backend::Sqlite => {
            let sql = format!("PRAGMA table_info({table})");
            let rows = sqlx::query::<sqlx::Any>(&sql).fetch_all(pool).await?;
            rows.iter()
                .filter_map(|row| row.try_get::<String, _>("name").ok())
                .collect()
        }
        Backend::Postgres => {
            let rows = sqlx::query::<sqlx::Any>(
                "SELECT column_name::text AS column_name FROM information_schema.columns \
                 WHERE table_schema = 'public' AND lower(table_name) = lower($1)",
            )
            .bind(&spec.table)
            .fetch_all(pool)
            .await?;
            rows.iter()
                .filter_map(|row| row.try_get::<String, _>("column_name").ok())
                .collect()
        }
    };

    for column in &spec.columns {
        let lower = column.name.to_lowercase();
        if existing
            .iter()
            .any(|name| name == column.name || name.to_lowercase() == lower)
        {
            continue;
        }
        let column_ident = column_ident(spec, column.name)?;
        let sql = format!(
            "ALTER TABLE {table} ADD COLUMN {column_ident} {}",
            type_for(column.kind, backend)
        );
        sqlx::query::<sqlx::Any>(&sql).execute(pool).await?;
    }
    Ok(())
}

pub async fn ensure_fixed_schema(pool: &AnyPool, backend: Backend) -> Result<()> {
    sqlx::query::<sqlx::Any>(
        "CREATE TABLE IF NOT EXISTS alembic_version (\
         version_num VARCHAR(32) NOT NULL PRIMARY KEY)",
    )
    .execute(pool)
    .await?;

    sqlx::query::<sqlx::Any>(
        "CREATE TABLE IF NOT EXISTS wiregate_migrations (\
         migration_type VARCHAR PRIMARY KEY, \
         completed BOOLEAN NOT NULL DEFAULT FALSE, \
         timestamp TIMESTAMP NOT NULL, \
         source_path TEXT, \
         version VARCHAR NOT NULL DEFAULT '1.0')",
    )
    .execute(pool)
    .await?;

    for spec in records::fixed_tables() {
        create_table(pool, &spec, backend).await?;
    }

    let row = sqlx::query::<sqlx::Any>("SELECT COUNT(*) AS count FROM alembic_version")
        .fetch_one(pool)
        .await?;
    let count: i64 = row.try_get::<i64, _>("count").unwrap_or(0);
    if count == 0 {
        sqlx::query::<sqlx::Any>("INSERT INTO alembic_version (version_num) VALUES ($1)")
            .bind("0002_cloudflare_tunnels")
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn ensure_config_schema(
    pool: &AnyPool,
    backend: Backend,
    config_name: &str,
) -> Result<()> {
    records::validate_identifier(config_name)?;
    for spec in records::config_tables(config_name) {
        create_table(pool, &spec, backend).await?;
    }
    Ok(())
}

pub fn placeholder(index: usize) -> String {
    // Numbered parameters work in both SQLite and PostgreSQL.
    format!("${index}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::peer_table;

    #[test]
    fn builds_sqlite_ddl() {
        let sql = create_table_sql(&peer_table("wg0"), Backend::Sqlite).unwrap();
        assert!(sql.contains("CREATE TABLE IF NOT EXISTS \"wg0\""));
        assert!(sql.contains("\"id\" TEXT PRIMARY KEY"));
        assert!(sql.contains("\"total_receive\" REAL"));
    }

    #[test]
    fn unquoted_api_key_columns_fold() {
        let spec = records::api_keys_table();
        assert_eq!(table_ident(&spec).unwrap(), "DashboardAPIKeys");
        assert_eq!(column_ident(&spec, "KeyId").unwrap(), "KeyId");
        assert_eq!(
            select_expression(&spec, "KeyId", true).unwrap(),
            "CAST(keyid AS TEXT) AS \"KeyId\""
        );
    }
}
