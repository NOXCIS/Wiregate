---
id: WG-BUG-001
severity: high
labels: [bug, docker, healthcheck]
component: Src/rust/healthcheck
---

# WG-BUG-001: Docker HEALTHCHECK marks healthy HTTPS dashboard unhealthy

## Summary

`/WireGate/healthcheck --dashboard` reports failure when the dashboard is
serving **HTTPS on port 80** (current non-root image behavior). Docker then
marks the container `unhealthy` even though `/api/health` returns HTTP 200
with `"status":"healthy"`.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- Image: local `Dockerfile.nonroot` build (`wiregate:local`)
- Dashboard: Uvicorn `https://0.0.0.0:80`
- Compose healthcheck: `["CMD", "/WireGate/healthcheck", "--dashboard"]`

## Steps to reproduce

1. Build and run the compose stack (`DASHBOARD_TYPE=scale` or `simple`).
2. Confirm dashboard is up:

   ```bash
   printf 'GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n' \
     | openssl s_client -connect 127.0.0.1:80 -quiet 2>/dev/null | head
   # → HTTP/1.1 200 OK … "status":"healthy"
   ```

3. Run the binary healthcheck inside the container:

   ```bash
   docker exec wiregate /WireGate/healthcheck --dashboard
   ```

4. Inspect Docker health:

   ```bash
   docker inspect --format='{{.State.Health.Status}}' wiregate
   ```

## Current behavior

```text
[✗] Dashboard: warning - Port listening but HTTP check failed
Some health checks failed
```

`docker inspect` → `health=unhealthy` (failing streak grows continuously).

## Expected behavior

If the dashboard answers HTTPS on `:80` (or any probed port), `--dashboard`
should report healthy and the Docker HEALTHCHECK should pass.

## Relevant code

`Src/rust/healthcheck/src/main.rs` — `check_dashboard()`:

1. Probes `http://127.0.0.1:80/` first.
2. Then `https://127.0.0.1:443/`.
3. Then `https://127.0.0.1:6060/`.
4. **Never probes `https://127.0.0.1:80/`.**

When TLS is bound on `:80`, step 1 sees the TCP port open, the cleartext HTTP
client fails, and the function returns early with
`"Port listening but HTTP check failed"` / `healthy: false` — without trying
HTTPS on that same port.

```156:197:Src/rust/healthcheck/src/main.rs
fn check_dashboard() -> HealthCheckResult {
    let http_url = format!("http://127.0.0.1:{DASHBOARD_HTTP_PORT}/");
    let (ok, msg) = check_http(&http_url, HTTP_TIMEOUT, false);
    // …
    if check_port("127.0.0.1", DASHBOARD_HTTP_PORT, SOCKET_TIMEOUT) {
        return HealthCheckResult {
            // …
            message: "Port listening but HTTP check failed".to_string(),
            healthy: false,
        };
    }
```

## Suggested fix

- After HTTP `:80` fails, try `https://127.0.0.1:80/` (insecure TLS for localhost).
- Or: if port 80 is open and HTTP fails, treat as “maybe TLS” and continue
  HTTPS probes on 80 before returning warning.
- Align HEALTHCHECK / docs with the port the dashboard actually binds
  (see WG-BUG-005).

## Workaround

Override compose healthcheck to hit `/api/health` over TLS, or ignore Docker
`unhealthy` and trust `/api/health`.
