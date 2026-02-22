# Manual Test: Empty Script Handlers (PreUp / PostUp / PreDown / PostDown)

**Server:** https://localhost:6060/#/signin  
**Login:** admin / admin

## What to Test

1. **Sign in** → Dashboard
2. **Open a configuration** that has empty PreUp or PostDown (e.g. **ADMINS** from a fresh setup).
3. **Edit configuration** (pencil/edit) so you see the Interface fields: Address, Listen Port, **PreUp**, **PreDown**, **PostUp**, **PostDown**.
4. **Empty hook (e.g. PreUp):**
   - PreUp path field should be **empty**.
   - Next to it you should see a **+** (plus) button with tooltip **"Add script"** (not only when the path is set).
5. **Click the + (Add script)** for PreUp:
   - A **code editor modal** should open.
   - Title: **"Add script - PreUp"** (not "Edit Script - (new)").
   - Content: `#!/bin/bash` and a blank line (default).
6. **Edit the script** (e.g. add a comment line):
   ```bash
   #!/bin/bash
   # PreUp script for testing
   ```
7. **Click Save** in the modal:
   - Modal closes.
   - Success message: e.g. "PreUp script created successfully".
   - **PreUp path field** should now show the new script path (e.g. `.../iptable-rules/ADMINS/preup.sh`).
   - You can click the **file icon** next to PreUp to **view** the script content (same as before).
8. **Repeat for PostDown** (often empty in ADMINS):
   - Click + for PostDown → Add script modal → add content → Save.
   - PostDown path should appear and view/edit should work.

## Expected Behavior Summary

| Step | Expected |
|------|----------|
| Empty PreUp/PostDown | + button visible next to empty path field |
| Click + | Modal opens with title "Add script - PreUp" (or PostDown etc.) |
| Default content | `#!/bin/bash` + newline |
| Save | Success message; path field populated; script viewable via file icon |
| After create | Same view/edit flow as existing PostUp/PreDown |

## Automated tests (empty script create)

The suite **`scripts/tests/test_iptables_scripts.sh`** tests the “add script when empty” flow via API:

- Creates a minimal config (no PreUp/PostDown).
- **Create PreUp when empty** – POST `/api/updateConfigTablesPreUp` with content → expects `status=true` and `data.path`.
- **Get PreUp after create** – POST `/api/getConfigTablesPreUp` → expects contents to include the script text.
- **Create PostDown when empty** – same for PostDown.
- **Get PostDown after create** – same for get.
- Cleanup (delete test config).

Run only this suite:

```bash
TEST_APP_URL=https://localhost:6060 CURL_INSECURE=1 bash scripts/tests/test_iptables_scripts.sh
```

Run all suites (includes the above):

```bash
TEST_APP_URL=https://localhost:6060 CURL_INSECURE=1 bash scripts/tests/run_all_tests.sh
```

Use `CURL_INSECURE=1` for HTTPS with a self-signed cert (e.g. localhost).

---

## Run-all-tests: fails and skips (explained)

**Fails (3 suites)**  
Previously, **test_auth**, **test_backups**, and **test_mesh** were reported as “failed” with **exit code 60**. That was **curl’s SSL error** when calling `https://localhost:6060` without `-k`: those scripts had direct `curl` calls that did not use `CURL_EXTRA_OPTS`, so with `TEST_APP_URL=https://...` and no `CURL_INSECURE=1`, curl exited 60 and the script exited (with `set -e`).  
**Fix:** All `curl` calls in those scripts now use `$CURL_EXTRA_OPTS`; when you set `CURL_INSECURE=1`, `test_helpers.sh` adds `-k`, so HTTPS to localhost works and those suites should pass.

**Skips (2)**  
“Skipped” comes from `test_skip()` in the scripts, for example:

- **Container not available** – e.g. `check_container` fails (Docker not running or no `wiregate` container); config/interface tests are skipped.
- **No test configuration available** – e.g. config creation failed, so dependent tests are skipped.
- **Cleanup test configuration** – if delete returned `status=false` (e.g. wrong payload: delete expects `Name`, not `ConfigurationName`); now fixed in `test_iptables_scripts.sh` so cleanup passes when the API succeeds.

So the earlier “Total Skipped: 2” were from one or more of these conditions, not from the empty-script logic.

---

## If Something Fails (manual UI)

- **"No PreUp script path found"** on Save → backend create path not used; check that `updateConfigTables*` calls `_create_and_persist_hook_script` when `script_paths` is empty.
- **Path not updating in UI** after Save → frontend not setting `data[key] = res.data.path`; check `saveCodeEditorContent` and API response `data.path`.
- **+ button not shown** → check `v-if` was removed and `@click` uses `data[key] ? viewScript(key) : openCodeEditorForNew(key)`.
