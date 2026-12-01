"""Regression test: WgTcpTunnelManager must never await while holding its lock.

GitLab pipeline 2749995870 (Aug 2026) failed test-api:core and stress:hammer
after commit 8ad0ec4 made the manager's DB methods async: enable/disable/
get_routes awaited asyncpg I/O inside ``with self._lock:`` where ``_lock`` is
a threading.Lock.  The CI tunnel stress fires enable/status/routes/disable
concurrently (concurrency 40), so one request held the lock while suspended
on an await and the next request's blocking acquire froze the entire uvicorn
event loop — every later request timed out (HTTP 000), the dashboard became
"unreachable", and the whole stress suite cascaded into failure.

The deadlock freezes the event loop, so the scenario runs in a subprocess
with a hard timeout: the pre-fix code trips the timeout, the fixed code
completes in well under a second.
"""

from __future__ import annotations

import subprocess
import sys
import textwrap
from pathlib import Path

_WIREGATE_DIR = Path(__file__).resolve().parents[1]

# Mirror conftest's placeholder-package bootstrap so the leaf module imports
# without the heavy FastAPI/DB package __init__ side effects.
_BOOTSTRAP = textwrap.dedent(
    """\
    import asyncio
    import pathlib
    import sys
    import types

    _WIREGATE = pathlib.Path(__WIREGATE_DIR_REPR__)
    _MODULES = _WIREGATE / "modules"

    def _placeholder(name, path):
        if name in sys.modules:
            return sys.modules[name]
        mod = types.ModuleType(name)
        mod.__path__ = [str(path)]
        mod.__package__ = name
        sys.modules[name] = mod
        return mod

    _placeholder("wiregate", _WIREGATE)
    _placeholder("wiregate.modules", _MODULES)
    _placeholder("wiregate.modules.DataBase", _MODULES / "DataBase")
    _placeholder("wiregate.modules.Utilities", _MODULES / "Utilities")
    # Avoid Security/__init__.py (bcrypt/FastAPI) when importing Validation helpers.
    _placeholder("wiregate.modules.Security", _MODULES / "Security")
    _placeholder("wiregate.modules.Config", _MODULES / "Config")

    sys.path.insert(0, str(_WIREGATE.parent))

    from wiregate.modules.Utilities.WgTcpTunnelManager import (
        WgTcpTunnelManager,
        WgTcpTunnelServer,
    )

    class FakeDb:
        \"\"\"Async DB double; the sleep simulates asyncpg round-trip latency.\"\"\"

        def __init__(self, delay=0.05):
            self.delay = delay

        async def save_wgtcptunnel_route(self, *args, **kwargs):
            await asyncio.sleep(self.delay)
            return True

        async def delete_wgtcptunnel_route(self, *args, **kwargs):
            await asyncio.sleep(self.delay)
            return True

        async def get_all_wgtcptunnel_routes(self):
            await asyncio.sleep(self.delay)
            return []

    class Manager(WgTcpTunnelManager):
        async def _get_db(self):
            return self._db

    # Never touch the real wg-tcp-tunnel binary in a unit test.
    WgTcpTunnelServer.start = lambda self: {"success": True, "pid": 999}
    WgTcpTunnelServer.stop = lambda self: {"success": True}

    async def main():
        mgr = Manager()
        mgr._db = FakeDb()
        cfgs = [(f"cfg{i}", 4443 + i, 51820 + i) for i in range(1, 5)]

        async def cycle(name, tcp_port, wg_port):
            # enable persists a route to the DB (an await); status and routes
            # contend on the same manager lock while that await is in flight —
            # exactly what the CI tunnel stress does at concurrency 40.
            await mgr.enable(name, tcp_port, wg_port)
            mgr.get_status()
            await mgr.get_routes()
            await mgr.disable(name)

        await asyncio.gather(*(cycle(*c) for c in cfgs))
        # The loop must still be alive and able to run fresh work afterwards.
        assert mgr.get_status()["count"] == 0
        return True

    asyncio.run(main())
    """
).replace("__WIREGATE_DIR_REPR__", repr(str(_WIREGATE_DIR)))


def test_tunnel_manager_concurrent_requests_do_not_deadlock():
    """Concurrent enable/status/routes/disable must complete without hanging."""
    proc = subprocess.run(
        [sys.executable, "-c", _BOOTSTRAP],
        capture_output=True,
        text=True,
        timeout=20,
    )
    assert proc.returncode == 0, (
        "tunnel manager deadlocked under concurrent requests\n"
        f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
    )
