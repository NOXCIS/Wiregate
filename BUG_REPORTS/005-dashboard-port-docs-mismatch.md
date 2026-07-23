---
id: WG-BUG-005
severity: low
labels: [bug, documentation, docker]
component: docs + docker-compose.yml + healthcheck
---

# WG-BUG-005: Docs/compose advertise `:6060` but runtime listens HTTPS `:80`

## Summary

Operators following `docker-compose.yml` / k8s / healthcheck comments expect the
dashboard on **6060** (or host mappings like `6060:6060`, `8443:443`). The
current non-root image runs Uvicorn on **`https://0.0.0.0:80`**, so naive port
maps fail until corrected to `80:80`.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- Image built from `Dockerfile.nonroot`
- Log line observed: `Uvicorn running on https://0.0.0.0:80`

## Steps to reproduce

1. Use stock `docker-compose.yml` port block:

   ```yaml
   ports:
     - "6060:6060/tcp"
   ```

2. Start the stack and curl `https://127.0.0.1:6060` → connection failure.
3. Inside the container: dashboard listens on `:80` (HTTPS), not `:6060`.

## Current behavior

| Source | Advertised dashboard port |
|--------|---------------------------|
| Root `docker-compose.yml` | `6060:6060/tcp` |
| `Src/rust/healthcheck` comment | “commonly runs on 6060” |
| k8s manifests / deploy scripts | 6060 |
| Actual runtime (this build) | **HTTPS :80** |
| Startup banner | `Access via: https://your-domain:6060` (also wrong) |

## Expected behavior

Single source of truth:

- Container listen port documented and published consistently, **or**
- Env var (e.g. `WGD_DASHBOARD_PORT`) controls listen + healthcheck + compose
  examples.

## Impact

Wastes deploy time; combines with WG-BUG-001 to make “is it up?” confusing
(`unhealthy` + wrong published port).

## Suggested fix

1. Decide canonical port (80 vs 6060 vs 443).
2. Update `docker-compose.yml`, `Docs/INSTALLATION.md`, k8s, healthcheck
   probes, and the `Access via:` banner in `wiregate.sh` together.
3. Add a compose comment: “Dashboard is HTTPS even on port 80.”
