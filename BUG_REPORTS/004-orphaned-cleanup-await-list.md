---
id: WG-BUG-004
severity: medium
labels: [bug, scale-mode, database]
component: Src/wiregate/modules/CORE/Bootstrap.py
---

# WG-BUG-004: Orphaned-config cleanup crashes: `await` on a list

## Summary

During startup configuration load, orphaned-configuration cleanup fails with:

```text
[ERROR] Error during orphaned configuration cleanup: object list can't be used in 'await' expression
```

Cleanup is best-effort (exception swallowed), but configs still load afterward.
The error indicates an async/API mismatch in the Redis/DB accessor path.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- `DASHBOARD_TYPE=scale`
- Seen on first boots of `wiregate:local` / blowfish-class images

## Steps to reproduce

1. Start scale-mode compose stack.
2. `docker compose logs wiregate | grep -i orphaned`

## Current behavior

```text
[INFO] Loading WireGuard configurations from: /etc/wireguard
[INFO] Found 4 configuration file(s)
[ERROR] Error during orphaned configuration cleanup: object list can't be used in 'await' expression
[INFO] Loading configuration: ADMINS
…
[INFO] Configuration loading complete: 4 loaded, 0 failed
```

## Expected behavior

Cleanup completes without exception (no-op when nothing is orphaned).

## Relevant code

```13:67:Src/wiregate/modules/CORE/Bootstrap.py
async def cleanup_orphaned_configurations(existing_config_files: set):
    …
        all_config_keys = await redis_manager.get_all_keys()
        …
                    if keys_to_delete:
                        redis_manager.delete_keys(keys_to_delete)  # missing await?
```

Issues to investigate:

1. **`delete_keys` is async** on `AsyncDatabaseManager` /
   `Validation` wrappers but is called **without `await`** at line 56.
2. **`NoOpAsyncManager`** in `Src/wiregate/modules/DataBase/Accessors.py`
   uses `async def __getattr__` returning sync lambdas that return `[]`.
   Attribute access + `await` interactions can yield
   `TypeError: object list can't be used in 'await' expression` if a list is
   awaited (e.g. awaiting the lambda result, or awaiting a non-coroutine
   return).

```28:59:Src/wiregate/modules/DataBase/Accessors.py
class NoOpAsyncManager:
    async def __getattr__(self, name):
        if name in (…, 'get_all_keys', …):
            return lambda *args, **kwargs: []
        …
        if name == 'delete_keys':
            return lambda *args, **kwargs: len(args[0]) if args else 0
```

Even when the real manager is active, line 56 should be:

```python
await redis_manager.delete_keys(keys_to_delete)
```

## Suggested fix

- Always `await` async manager methods in `cleanup_orphaned_configurations`.
- Replace `async def __getattr__` on `NoOpAsyncManager` with explicit async
  stub methods (or sync `__getattr__` returning async callables) so
  `await manager.get_all_keys()` is well-defined.
- Add a unit/integration test that runs orphaned cleanup under both
  `simple` and `scale` with empty Redis.
