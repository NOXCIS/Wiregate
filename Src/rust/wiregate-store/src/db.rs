// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};
use sqlx::any::AnyPoolOptions;
use sqlx::{AnyPool, Row};

use crate::error::{Result, StoreError};
use crate::records::{self, ColumnKind, TableSpec};
use crate::schema::{self, Backend};

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub url: String,
    pub max_connections: u32,
    pub min_connections: u32,
}

impl StoreConfig {
    pub fn sqlite(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        Self {
            url: format!("sqlite://{}?mode=rwc", path.display()),
            max_connections: 10,
            min_connections: 1,
        }
    }

    pub fn postgres(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            max_connections: 40,
            min_connections: 4,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Store {
    pool: AnyPool,
    backend: Backend,
}

impl Store {
    pub async fn connect(config: &StoreConfig) -> Result<Self> {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(sqlx::any::install_default_drivers);

        let backend = Backend::from_url(&config.url);
        if backend.is_sqlite() {
            if let Some(path) = sqlite_file_path(&config.url) {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|err| {
                            StoreError::Other(format!(
                                "failed to create database directory {}: {err}",
                                parent.display()
                            ))
                        })?;
                    }
                }
            }
        }

        let pool = AnyPoolOptions::new()
            .max_connections(config.max_connections.max(1))
            .min_connections(config.min_connections.min(config.max_connections).max(1))
            .acquire_timeout(Duration::from_secs(30))
            .after_connect(move |conn, _meta| {
                Box::pin(async move {
                    if backend.is_sqlite() {
                        sqlx::query::<sqlx::Any>("PRAGMA journal_mode=WAL")
                            .execute(&mut *conn)
                            .await?;
                        sqlx::query::<sqlx::Any>("PRAGMA busy_timeout=30000")
                            .execute(&mut *conn)
                            .await?;
                        sqlx::query::<sqlx::Any>("PRAGMA foreign_keys=ON")
                            .execute(&mut *conn)
                            .await?;
                    }
                    Ok(())
                })
            })
            .connect(&config.url)
            .await?;

        let store = Self { pool, backend };
        store.ensure_fixed_schema().await?;
        Ok(store)
    }

    pub async fn connect_sqlite_memory() -> Result<Self> {
        let config = StoreConfig {
            url: "sqlite::memory:".to_string(),
            max_connections: 1,
            min_connections: 1,
        };
        Self::connect(&config).await
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn pool(&self) -> &AnyPool {
        &self.pool
    }

    pub async fn ensure_fixed_schema(&self) -> Result<()> {
        schema::ensure_fixed_schema(&self.pool, self.backend).await
    }

    pub async fn ensure_config_schema(&self, config_name: &str) -> Result<()> {
        schema::ensure_config_schema(&self.pool, self.backend, config_name).await
    }

    pub async fn table_exists(&self, table: &str) -> Result<bool> {
        records::validate_identifier(table)?;
        let count: i64 = match self.backend {
            Backend::Sqlite => {
                let sql = "SELECT COUNT(*) AS count FROM sqlite_master WHERE type='table' AND lower(name)=lower($1)";
                sqlx::query::<sqlx::Any>(sql)
                    .bind(table)
                    .fetch_one(&self.pool)
                    .await?
                    .try_get("count")?
            }
            Backend::Postgres => sqlx::query::<sqlx::Any>(
                "SELECT COUNT(*) AS count FROM information_schema.tables \
                     WHERE table_schema='public' AND lower(table_name)=lower($1)",
            )
            .bind(table)
            .fetch_one(&self.pool)
            .await?
            .try_get("count")?,
        };
        Ok(count > 0)
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query::<sqlx::Any>("SELECT 1")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list(&self, spec: &TableSpec) -> Result<Vec<Map<String, Value>>> {
        let table = schema::table_ident(spec)?;
        let columns = self.select_columns(spec)?;
        let key = schema::column_ident(spec, spec.key)?;
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {}",
            columns.join(", "),
            table,
            key
        );
        let rows = sqlx::query::<sqlx::Any>(&sql).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(|row| row_to_json(row, spec)).collect())
    }

    pub async fn get(&self, spec: &TableSpec, key: &str) -> Result<Option<Map<String, Value>>> {
        let table = schema::table_ident(spec)?;
        let columns = self.select_columns(spec)?;
        let key_col = schema::column_ident(spec, spec.key)?;
        let sql = format!(
            "SELECT {} FROM {} WHERE {} = $1 LIMIT 1",
            columns.join(", "),
            table,
            key_col
        );
        let row = sqlx::query::<sqlx::Any>(&sql)
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|row| row_to_json(&row, spec)))
    }

    pub async fn count(&self, spec: &TableSpec) -> Result<i64> {
        let table = schema::table_ident(spec)?;
        let row = sqlx::query::<sqlx::Any>(&format!("SELECT COUNT(*) AS count FROM {table}"))
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>("count").unwrap_or(0))
    }

    pub async fn delete(&self, spec: &TableSpec, key: &str) -> Result<bool> {
        let table = schema::table_ident(spec)?;
        let key_col = schema::column_ident(spec, spec.key)?;
        let result = sqlx::query::<sqlx::Any>(&format!("DELETE FROM {table} WHERE {key_col} = $1"))
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn upsert(&self, spec: &TableSpec, record: &Map<String, Value>) -> Result<()> {
        let key_value = record
            .get(spec.key)
            .ok_or_else(|| StoreError::Other(format!("record is missing key {}", spec.key)))?;
        let _key_string = value_to_key(key_value);
        let mut pairs: Vec<(&str, &Value)> = Vec::new();
        for column in &spec.columns {
            if let Some(value) = record.get(column.name) {
                pairs.push((column.name, value));
            }
        }
        if !pairs.iter().any(|(name, _)| *name == spec.key) {
            return Err(StoreError::Other(format!(
                "record is missing key {}",
                spec.key
            )));
        }

        let table = schema::table_ident(spec)?;
        let mut columns = Vec::new();
        let mut placeholders = Vec::new();
        for (index, (name, _)) in pairs.iter().enumerate() {
            columns.push(schema::column_ident(spec, name)?);
            placeholders.push(bind_placeholder(
                index + 1,
                column_kind(spec, name),
                self.backend,
            ));
        }
        let updates: Vec<String> = pairs
            .iter()
            .filter(|(name, _)| *name != spec.key)
            .map(|(name, _)| {
                let ident = schema::column_ident(spec, name)?;
                Ok(format!("{ident} = EXCLUDED.{ident}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let key_col = schema::column_ident(spec, spec.key)?;
        let conflict = if updates.is_empty() {
            format!("ON CONFLICT ({key_col}) DO NOTHING")
        } else {
            format!(
                "ON CONFLICT ({key_col}) DO UPDATE SET {}",
                updates.join(", ")
            )
        };
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({}) {conflict}",
            columns.join(", "),
            placeholders.join(", ")
        );
        let mut query = sqlx::query::<sqlx::Any>(&sql);
        for (name, value) in &pairs {
            let kind = column_kind(spec, name);
            query = bind_value(query, value, kind, self.backend);
        }
        query.execute(&self.pool).await?;
        Ok(())
    }

    pub async fn update(
        &self,
        spec: &TableSpec,
        key: &str,
        record: &Map<String, Value>,
    ) -> Result<bool> {
        let table = schema::table_ident(spec)?;
        let key_col = schema::column_ident(spec, spec.key)?;
        let mut assignments = Vec::new();
        let mut values: Vec<(&str, &Value)> = Vec::new();
        for column in &spec.columns {
            if column.name == spec.key {
                continue;
            }
            if let Some(value) = record.get(column.name) {
                let index = values.len() + 1;
                assignments.push(format!(
                    "{} = {}",
                    schema::column_ident(spec, column.name)?,
                    bind_placeholder(index, column.kind, self.backend)
                ));
                values.push((column.name, value));
            }
        }
        if assignments.is_empty() {
            return Ok(false);
        }
        let key_index = values.len() + 1;
        let sql = format!(
            "UPDATE {table} SET {} WHERE {key_col} = {}",
            assignments.join(", "),
            schema::placeholder(key_index)
        );
        let mut query = sqlx::query::<sqlx::Any>(&sql);
        for (name, value) in &values {
            query = bind_value(query, value, column_kind(spec, name), self.backend);
        }
        query = query.bind(key);
        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn insert(&self, spec: &TableSpec, record: &Map<String, Value>) -> Result<()> {
        let table = schema::table_ident(spec)?;
        let mut pairs = Vec::new();
        for column in &spec.columns {
            if let Some(value) = record.get(column.name) {
                pairs.push((column.name, value));
            }
        }
        let columns: Vec<String> = pairs
            .iter()
            .map(|(name, _)| schema::column_ident(spec, name))
            .collect::<Result<Vec<_>>>()?;
        let placeholders: Vec<String> = pairs
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                bind_placeholder(index + 1, column_kind(spec, name), self.backend)
            })
            .collect();
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            columns.join(", "),
            placeholders.join(", ")
        );
        let mut query = sqlx::query::<sqlx::Any>(&sql);
        for (name, value) in &pairs {
            query = bind_value(query, value, column_kind(spec, name), self.backend);
        }
        query.execute(&self.pool).await?;
        Ok(())
    }

    fn select_columns(&self, spec: &TableSpec) -> Result<Vec<String>> {
        spec.columns
            .iter()
            .map(|column| schema::select_expression(spec, column.name, true))
            .collect()
    }
}

fn sqlite_file_path(url: &str) -> Option<std::path::PathBuf> {
    let raw = url.strip_prefix("sqlite://")?;
    let raw = raw.split('?').next().unwrap_or(raw);
    if raw.is_empty() || raw == ":memory:" {
        None
    } else {
        Some(std::path::PathBuf::from(raw))
    }
}

fn column_kind(spec: &TableSpec, name: &str) -> ColumnKind {
    spec.columns
        .iter()
        .find(|column| column.name == name)
        .map(|column| column.kind)
        .unwrap_or(ColumnKind::Text)
}

fn value_to_key(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        other => other.to_string(),
    }
}

fn value_as_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn bind_placeholder(index: usize, kind: ColumnKind, backend: Backend) -> String {
    let placeholder = schema::placeholder(index);
    if backend.is_sqlite() || kind != ColumnKind::Timestamp {
        return placeholder;
    }
    // Python-created PostgreSQL tables store these columns as TIMESTAMP while
    // the generic store binds ISO-8601 strings through sqlx::Any. Cast the
    // parameter so PostgreSQL accepts the text representation on both legacy
    // and freshly-created schemas.
    format!("CAST({placeholder} AS TIMESTAMP)")
}

fn bind_value<'q>(
    query: sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>>,
    value: &'q Value,
    kind: ColumnKind,
    backend: Backend,
) -> sqlx::query::Query<'q, sqlx::Any, sqlx::any::AnyArguments<'q>> {
    if value.is_null() {
        return match kind {
            ColumnKind::Integer => query.bind(Option::<i64>::None),
            ColumnKind::Real => query.bind(Option::<f64>::None),
            ColumnKind::Bool => {
                if backend.is_sqlite() {
                    query.bind(Option::<i64>::None)
                } else {
                    query.bind(Option::<bool>::None)
                }
            }
            ColumnKind::Text | ColumnKind::Timestamp => query.bind(Option::<String>::None),
        };
    }
    match kind {
        ColumnKind::Integer => query.bind(
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|value| value as i64))
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
                .unwrap_or(0),
        ),
        ColumnKind::Real => query.bind(
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
                .unwrap_or(0.0),
        ),
        ColumnKind::Bool => {
            let truthy = value
                .as_bool()
                .unwrap_or_else(|| value.as_i64().map(|value| value != 0).unwrap_or(false));
            if backend.is_sqlite() {
                query.bind(if truthy { 1i64 } else { 0i64 })
            } else {
                query.bind(truthy)
            }
        }
        ColumnKind::Text | ColumnKind::Timestamp => query.bind(value_as_string(value)),
    }
}

fn row_to_json(row: &sqlx::any::AnyRow, spec: &TableSpec) -> Map<String, Value> {
    let mut map = Map::new();
    for column in &spec.columns {
        let raw: Option<String> = row.try_get(column.name).unwrap_or(None);
        let value = match raw {
            None => Value::Null,
            Some(raw) => match column.kind {
                ColumnKind::Integer => raw
                    .parse::<i64>()
                    .map(Value::from)
                    .unwrap_or_else(|_| Value::String(raw)),
                ColumnKind::Real => raw
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(raw)),
                ColumnKind::Bool => Value::Bool(matches!(
                    raw.as_str(),
                    "1" | "t" | "T" | "true" | "TRUE" | "yes" | "on"
                )),
                ColumnKind::Text | ColumnKind::Timestamp => Value::String(raw),
            },
        };
        map.insert(column.name.to_string(), value);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records;
    use serde_json::json;

    #[tokio::test]
    async fn peer_round_trip() {
        let store = Store::connect_sqlite_memory().await.unwrap();
        store.ensure_config_schema("wg0").await.unwrap();
        let spec = records::peer_table("wg0");
        let record = json!({
            "id": "peer1",
            "name": "laptop",
            "allowed_ip": "10.0.0.2/32",
            "traffic": "[]",
            "mtu": 1420,
            "keepalive": 25,
            "wgtcptunnel_enabled": true
        });
        store
            .upsert(&spec, record.as_object().unwrap())
            .await
            .unwrap();
        let loaded = store.get(&spec, "peer1").await.unwrap().unwrap();
        assert_eq!(loaded["name"], "laptop");
        assert_eq!(loaded["mtu"], 1420);
        assert_eq!(loaded["wgtcptunnel_enabled"], true);
        let all = store.list(&spec).await.unwrap();
        assert_eq!(all.len(), 1);
    }

    #[tokio::test]
    async fn config_tables_have_expected_names() {
        let store = Store::connect_sqlite_memory().await.unwrap();
        store.ensure_config_schema("awg0").await.unwrap();
        for name in [
            "awg0",
            "awg0_restrict_access",
            "awg0_deleted",
            "awg0_transfer",
            "awg0_cps_metrics",
        ] {
            assert!(store.table_exists(name).await.unwrap(), "{name}");
        }
    }

    #[tokio::test]
    async fn api_key_table_works() {
        let store = Store::connect_sqlite_memory().await.unwrap();
        let spec = records::api_keys_table();
        let record = json!({
            "KeyId": "abcd1234",
            "KeyHash": "hash",
            "CreatedAt": "2026-01-01 00:00:00",
            "ExpiredAt": null
        });
        store
            .upsert(&spec, record.as_object().unwrap())
            .await
            .unwrap();
        let loaded = store.get(&spec, "abcd1234").await.unwrap().unwrap();
        assert_eq!(loaded["KeyHash"], "hash");
    }

    /// Simulates opening an `orangutan-v2.0.1` SQLite database: the v2 fixed
    /// tables, a v2 peer table with fewer columns, and existing rows. Bootstrap
    /// must be additive — every pre-existing row still loads unchanged and new
    /// columns are added without a destructive rebuild.
    #[tokio::test]
    async fn upgrades_v2_sqlite_database_without_losing_rows() {
        sqlx::any::install_default_drivers();
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("wiregate.db");
        let url = format!("sqlite://{}?mode=rwc", db_path.display());
        let raw = AnyPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();

        let v2_schema = include_str!("../../test-corpora/wiregate/fixed_tables.sql");
        for statement in v2_schema.split(';') {
            let statement = statement.trim();
            if !statement.is_empty() {
                sqlx::query::<sqlx::Any>(statement)
                    .execute(&raw)
                    .await
                    .unwrap();
            }
        }

        // A v2 peer table intentionally missing columns that v3 adds.
        sqlx::query::<sqlx::Any>(
            "CREATE TABLE \"wg0\" (\
             \"id\" TEXT PRIMARY KEY, \"name\" TEXT, \"allowed_ip\" TEXT, \"traffic\" TEXT)",
        )
        .execute(&raw)
        .await
        .unwrap();
        sqlx::query::<sqlx::Any>(
            "INSERT INTO \"wg0\" (id, name, allowed_ip, traffic) \
             VALUES ('peer-v2', 'legacy-laptop', '10.9.0.2/32', '[]')",
        )
        .execute(&raw)
        .await
        .unwrap();

        sqlx::query::<sqlx::Any>(
            "INSERT INTO \"PeerJobs\" \
             (id, \"JobID\", \"Configuration\", \"Peer\", \"Field\", \"Operator\", \"Value\", \
              \"CreationDate\", \"ExpireDate\", \"Action\") \
             VALUES ('job-row', 'job-v2', 'wg0', 'peer-v2', 'total_receive', '>=', '100', \
                     '2026-01-01 00:00:00', '2026-01-02 00:00:00', 'restrict')",
        )
        .execute(&raw)
        .await
        .unwrap();

        sqlx::query::<sqlx::Any>(
            "INSERT INTO DashboardAPIKeys (KeyId, KeyHash, CreatedAt) \
             VALUES ('legacy-key', 'legacy-hash', '2026-01-01 00:00:00')",
        )
        .execute(&raw)
        .await
        .unwrap();

        raw.close().await;

        // Opening through Store::connect runs the v3 bootstrap/migrations.
        let store = Store::connect(&StoreConfig::sqlite(&db_path))
            .await
            .unwrap();

        let jobs = store.list(&records::jobs_table()).await.unwrap();
        assert_eq!(jobs.len(), 1, "pre-existing job must survive upgrade");
        assert_eq!(jobs[0]["JobID"], "job-v2");
        assert_eq!(jobs[0]["Action"], "restrict");

        let key = store
            .get(&records::api_keys_table(), "legacy-key")
            .await
            .unwrap()
            .expect("legacy API key must survive upgrade");
        assert_eq!(key["KeyHash"], "legacy-hash");
        assert!(key.contains_key("ExpiredAt"), "new column must be added");

        // Add the v3 peer columns and read the v2 row back through the full
        // column projection.
        store.ensure_config_schema("wg0").await.unwrap();
        let peers = store.list(&records::peer_table("wg0")).await.unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0]["name"], "legacy-laptop");
        assert_eq!(peers[0]["allowed_ip"], "10.9.0.2/32");
        assert!(
            peers[0].contains_key("mtu"),
            "v3 peer column mtu must exist after upgrade"
        );

        // A subsequent connect is idempotent (rollback-safe: no table rebuilds,
        // drops, or duplicate migration rows).
        drop(store);
        let reopened = Store::connect(&StoreConfig::sqlite(&db_path))
            .await
            .unwrap();
        assert_eq!(
            reopened.list(&records::jobs_table()).await.unwrap().len(),
            1
        );
        assert_eq!(
            reopened
                .list(&records::peer_table("wg0"))
                .await
                .unwrap()
                .len(),
            1
        );
        let versions: i64 =
            sqlx::query::<sqlx::Any>("SELECT COUNT(*) AS count FROM alembic_version")
                .fetch_one(reopened.pool())
                .await
                .unwrap()
                .try_get("count")
                .unwrap();
        assert_eq!(versions, 1);
    }
}
