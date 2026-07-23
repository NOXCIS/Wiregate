---
id: WG-BUG-002
severity: high
labels: [bug, tor, configuration]
component: Src/wiregate.sh
---

# WG-BUG-002: `WGD_TOR_PROXY=false` still starts Tor + Vanguards

## Summary

Setting `WGD_TOR_PROXY=false` in `.env` does **not** skip Tor / Vanguards
startup. The install path always generates torrc files and starts Tor unless
`TESTING_MODE=true`.

## Environment

- Commit: `31c0530c1cebac57dca47e6fd071ff3d35e956f0`
- `.env`: `WGD_TOR_PROXY=false`
- Fresh compose up with empty/minimal `./configs/tor` bind mount

## Steps to reproduce

1. Set in `.env`:

   ```bash
   WGD_TOR_PROXY=false
   ```

2. Start the stack: `docker compose up -d`
3. Watch logs: `docker compose logs -f wiregate | grep -i TOR`

## Current behavior

Logs still show:

```text
[TOR] Generating torrc to /WireGate/tor/torrc...
[TOR] Starting Tor & VanGuards ...
[TOR] Starting main Tor instance with command: sudo -u tor tor -f /etc/tor/torrc
```

On first boot with an empty `./configs/tor` mount this also produced:

```text
[warn] Unable to open configuration file "/etc/tor/torrc".
[TOR] ERROR: Main Tor process … died immediately.
```

(Tor later succeeded after configs were generated into the staging path.)

## Expected behavior

When `WGD_TOR_PROXY=false`:

- Do not generate/start Tor or Vanguards.
- Do not block or spam startup waiting for Tor log files.
- Document clearly that `TESTING_MODE=true` is CI-only and not the operator
  knob for “disable Tor”.

## Relevant code

`WGD_TOR_PROXY` is read and used for at least one conditional path:

```335:335:Src/wiregate.sh
WGD_TOR_PROXY="${WGD_TOR_PROXY:-false}"
```

```1410:1410:Src/wiregate.sh
    if [[ "$WGD_TOR_PROXY" == "true" ]]; then
```

But the main install/startup sequence **unconditionally** starts Tor after the
dashboard:

```1693:1703:Src/wiregate.sh
    make_torrc
    make_dns_torrc
    publish_tor_configs || true
    if [[ "${TESTING_MODE:-}" == "true" ]]; then
        echo "[WIREGATE] TESTING_MODE=true — skipping Tor/Vanguards startup …"
    else
        run_tor_flux &
        init_tor_vanguards
    fi
```

So the only skip switch is `TESTING_MODE`, not `WGD_TOR_PROXY`.

## Suggested fix

Gate `make_torrc` / `publish_tor_configs` / `run_tor_flux` /
`init_tor_vanguards` on `WGD_TOR_PROXY=true` (or a dedicated
`WGD_TOR_ENABLE`). Keep `TESTING_MODE` as an additional CI override.

Update `Docs/CONFIGURATION.md` / `example.env.txt` to match actual behavior.

## Workaround

- Accept Tor running, or
- Set `TESTING_MODE=true` (undesirable outside CI — may skip other checks), or
- Patch `wiregate.sh` locally to honor `WGD_TOR_PROXY`.
