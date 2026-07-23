---
id: WG-BUG-003
severity: medium
labels: [bug, scale-mode, database]
component: Src/wiregate/modules/Config/DashboardConfig.py
---

# WG-BUG-003: Scale mode logs `PRAGMA` SQL error against PostgreSQL

## Summary

With `DASHBOARD_TYPE=scale`, startup logs:

```text
ERROR [wiregate] Failed to execute query: syntax error at or near "PRAGMA"
```

SQLite `PRAGMA table_info(...)` is issued against PostgreSQL. There is a
fallback path, but the failed query is still logged at **ERROR** level and
looks like a hard failure.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- `DASHBOARD_TYPE=scale`
- Postgres 15 + Redis 7 via compose

## Steps to reproduce

1. Configure scale mode (`.env` + postgres/redis services).
2. `docker compose up -d`
3. `docker compose logs wiregate | grep -i PRAGMA`

## Current behavior

Error line appears during dashboard/API-key schema probing. App continues and
`/api/health` can still report healthy.

## Expected behavior

- Scale mode should query `information_schema` (or use a dialect helper)
  **without** attempting SQLite `PRAGMA`.
- If a fallback is intentional, the first failure should be debug/trace, not
  `ERROR Failed to execute query`.

## Relevant code

```121:138:Src/wiregate/modules/Config/DashboardConfig.py
        if table_exists:
            # Check for legacy schema (has 'Key' column instead of 'KeyId')
            try:
                rows = await manager.execute_query("PRAGMA table_info(DashboardAPIKeys)")
                if rows:
                    column_names = [row.get('name', '') for row in rows]
                    has_legacy_schema = 'Key' in column_names and 'KeyId' not in column_names
            except Exception:
                # PRAGMA only works on SQLite; for PostgreSQL check information_schema
                try:
                    rows = await manager.execute_query(
                        "SELECT column_name FROM information_schema.columns "
                        "WHERE table_name = 'dashboardapikeys' AND column_name = 'key'"
                    )
```

Comment acknowledges PRAGMA is SQLite-only, but the Postgres path still pays
the failed query + ERROR log from `execute_query`.

Related PRAGMA usage (SQLite-only modules — fine when simple mode):

- `Src/wiregate/modules/DataBase/SqliteManager.py`
- `Src/wiregate/modules/DataBase/Migrations.py`

## Suggested fix

Branch on `DASHBOARD_TYPE` / manager dialect before choosing the schema probe:

```python
if manager.dialect == "sqlite":
    rows = await manager.execute_query("PRAGMA table_info(...)")
else:
    rows = await manager.execute_query("SELECT column_name FROM information_schema…")
```

Avoid try/except-as-control-flow for expected dialect differences.
