# Investigation: User-Reported Issues (v3.1.1)

This document summarizes investigation of issues reported by a user regarding the admin web panel, connection problems, and DNS/Pi-hole behavior.

---

## 1. PreUp / PreDown / PostUp / PostDown in Web Panel

### Reported
- PreUp/PreDown/PostUp/PostDown are "mixed up" in the admin web panel.
- These hooks cannot be edited via the web; only by editing RAW config.

### Findings

**Backend and API**
- In `Core.py`, the four attributes and their getters (`getPreUp`, `getPostUp`, `getPreDown`, `getPostDown`) are correctly mapped.
- API endpoints `getConfigTablesPreUp`, `getConfigTablesPostUp`, etc. each call the matching getter and return the correct script content.
- `toJson()` returns `PreUp`, `PreDown`, `PostUp`, `PostDown` in the correct order and with correct keys.
- Config file parsing in `__parseConfigurationFileSync` uses `setattr(self, key, value)` with the key from the file, so Interface keys are not swapped during parse.

**Initial config from shell (`wiregate.sh`)**
- `wg_config_zones()` only writes **PostUp** and **PreDown** to the conf file (no PreUp, no PostDown):
  - `PostUp = $post_up` (e.g. `./iptable-rules/Admins/postup.sh`)
  - `PreDown = $pre_down` (e.g. `./iptable-rules/Admins/postdown.sh`)
- So for a fresh ADMINS.conf, PreUp and PostDown are empty.

**Web editing behavior**
- The edit-Configuration UI loads script content via `getConfigTables${type}` (e.g. `getConfigTablesPreUp`).
- The **update** endpoints require the corresponding getter to return at least one script path (e.g. `getPreUp()`). If the config has no PreUp/PostDown paths (as with the initial ADMINS setup), those getters return `[]`, so:
  - Get returns "No PreUp scripts found" / "No PostDown scripts found".
  - Update returns "No PreUp script path found" / "No PostDown script path found".
- So **PreUp and PostDown cannot be edited via the script UI** when they are empty; only RAW edit works. That matches the report.

**Conclusion**
- There is no confirmed mix-up of the four hook names in backend or API; the limitation is that **only hooks that already have a script path** can be edited via the web (PostUp and PreDown in the default setup). PreUp and PostDown are empty initially and therefore not editable via the script UI.
- If the user sees wrong content under a label, that would be a separate frontend/display bug and would need a concrete example (which field, which config) to trace.

**Recommendations**
- Allow creating/editing PreUp and PostDown from the UI even when they are currently empty (e.g. create default script files or allow setting the path/content from the form).
- Optionally add PreUp/PostDown to the initial shell-generated config if they are required for the user’s use case.

---

## 2. Connection Problem: Fresh Setup vs After Deleting “Master Key”

### Reported
- From a fresh project, creating a peer in Admins often makes connection impossible (or only sometimes works).
- If the user deletes the “Master key” first and then creates a peer, connection works.

### What is the “Master Key”?
- **Master Key** is a special peer and client config created by `make_master_config()` in `wiregate.sh`.
- When the ADMINS interface is first created (`wg_config_zones` with index 0), the script calls `make_master_config`.
- It:
  - Adds a peer to `ADMINS.conf` with `AllowedIPs = 10.0.0.254/32` and a generated key pair + preshared key.
  - Writes a client config to `./master-key/master.conf` (mounted at `./configs/master-key` in Docker) for that peer (address 10.0.0.254/32, same preshared key, etc.).
- So “Master Key” = this pre-generated peer + the `master.conf` client file. Deleting it = removing that peer from ADMINS (and optionally deleting `master.conf`).

### Possible causes for “works only after deleting Master Key”

1. **Config path bug in `addPeersAsync` (confirmed)**  
   In `Core.py` around line 756, when adding a peer and writing the name comment to the config file, the path is **hardcoded**:
   ```python
   config_path = f"/etc/wireguard/{self.Name}.conf"
   ```
   Everywhere else the code uses `DashboardConfig.GetConfig("Server", "wg_conf_path")[1]`. So:
   - If `wg_conf_path` is not `/etc/wireguard` (e.g. custom or container path), the name comment is written to the wrong file.
   - After `wg-quick save`, the “real” config (at `wg_conf_path`) is updated from the running interface; the file we wrote to might be a different path, so name comments and file state can be inconsistent.
   - This can lead to confusing behavior when the Master Key peer exists (e.g. first peer in file, or only peer before user-added peers). **Fix:** use the same config path as the rest of the app (see fix below).

2. **Order / timing**  
   - Master Key is appended to ADMINS.conf by the shell. Peers added from the dashboard are applied with `wg set` and then `wg-quick save`. If the on-disk path is wrong (as above), save might overwrite or reorder peers in a way that interacts badly with the Master Key peer.

3. **Duplicate or conflicting peer**  
   - Unlikely to be “same public key” (Master Key uses a dedicated key), but worth verifying that deleting the Master Key does not remove some other conflicting state (e.g. bad file path leading to a half-updated config).

**Conclusion**
- The hardcoded `config_path` in `addPeersAsync` is a real bug and should be fixed so that peer name comments and config file updates use the same path as the rest of the application. This may contribute to the “connection works only after deleting Master Key” behavior.

---

## 3. DNS / Pi-hole: All Requests from Wiregate Container IP

### Reported
- In Pi-hole, all passing requests appear as coming from the Wiregate container’s local IP.
- User normally fixes this by configuring iptables in PreUp and adding routes in the Pi-hole container so that each VPN client is visible separately in Pi-hole. This approach did not work with Wiregate.

### Context
- With a single VPN gateway, DNS (e.g. to Pi-hole) often goes through the gateway, so Pi-hole sees the gateway’s IP (here, the Wiregate container) instead of individual client IPs.
- To get per-client visibility, you typically need:
  - **PreUp/PostUp**: iptables or routing so that DNS from each client (e.g. 10.0.0.x) is forwarded or marked in a way that preserves or exposes client IP (e.g. policy routing, NAT, or forwarding rules that Pi-hole can see).
  - **Pi-hole / network**: Routes or firewall rules so that traffic from the VPN subnet (or from the Wiregate host) is accepted and, if possible, attributed to the right client (e.g. by using the client’s VPN IP in the path to Pi-hole).

### Why it might not work here
- PreUp/PostUp scripts may not be applied as expected (e.g. only PostUp/PreDown are set by default; PreUp/PostDown are empty and not editable via UI).
- Scripts are run by the process that brings the interface up (e.g. wg-quick); in containers, that may run as root or in a limited network namespace, so iptables or routing might not affect the host or other containers in the way the user assumes.
- Pi-hole might be in another container; without proper routing or NAT between Wiregate and Pi-hole (and possibly the host), the source IP seen by Pi-hole can remain the Wiregate container’s IP.

**Recommendations**
- Document the intended networking model (Wiregate container, host, Pi-hole container, VPN subnet) and where DNS is supposed to be visible (e.g. on host, in Pi-hole container).
- Document how PreUp/PostUp (and if needed PreDown/PostDown) are run (which namespace, which user) and what iptables/routing is feasible (e.g. only inside the container vs. on the host).
- Provide or reference an example PreUp/PostUp snippet for “send DNS from VPN clients to Pi-hole with client IP preserved (or identifiable)” and any required Pi-hole/host routing, with the caveat that container/host networking may require host-level or host-network setup.

---

## 4. Bug Fix: Config Path in `addPeersAsync`

**File:** `Src/wiregate/modules/Core.py`  
**Issue:** Line 756 uses a hardcoded path for the config file when adding peer name comments:

```python
config_path = f"/etc/wireguard/{self.Name}.conf"
```

**Change:** Use the same config path as the rest of the application:

```python
config_path = os.path.join(DashboardConfig.GetConfig("Server", "wg_conf_path")[1], f'{self.Name}.conf')
```

This ensures that:
- Name comments are written to the same file that the dashboard and wg-quick use.
- Behavior is consistent when `wg_conf_path` is set to a non-default value (e.g. Docker or custom install).

---

## Summary

| Issue | Status | Action |
|-------|--------|--------|
| PreUp/PostUp/PreDown/PostDown “mixed up” | No backend mix-up found | If user has a concrete example (which field shows which content), re-check frontend/API for that case. |
| Cannot edit hooks via web, only RAW | By design with current logic | PreUp/PostDown are empty by default; script UI only edits when a script path exists. Consider allowing creating/editing empty hooks from UI. |
| Connection fails until Master Key removed | Likely related to config path bug | Fix hardcoded `config_path` in `addPeersAsync` (done in code). |
| DNS in Pi-hole from container IP only | Environment/design | Document networking and PreUp/PostUp limits; provide example for per-client DNS visibility where feasible. |
