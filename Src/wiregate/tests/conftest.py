"""Pytest bootstrap for WireGate pure-logic unit tests.

These tests exercise genuinely unit-testable pure functions inside
``Src/wiregate/modules`` (input validators, SQL-identifier guards, IP/DNS
parsing, timestamp (de)serialisation) WITHOUT booting the FastAPI app, a
database, Redis, or the compose stack.

The wiregate module packages have heavy ``__init__.py`` side effects
(``Security/__init__.py`` pulls in FastAPI + the whole middleware stack,
``DataBase/__init__.py`` pulls in asyncpg/redis/aiosqlite).  To keep the unit
suite fast and dependency-free we register *lightweight placeholder packages*
in ``sys.modules`` BEFORE importing any leaf module.  Because the package
objects already exist in ``sys.modules`` (with ``__path__`` set), Python loads
the real leaf submodules on demand via the parent ``__path__`` but never
executes the real ``__init__.py`` aggregators.

A tiny stub is also injected for ``wiregate.modules.Security`` so that
``Utilities/Helpers.py``'s top-level ``from ..Security import
execute_wg_command, execute_secure_command`` resolves without dragging in the
real (FastAPI-dependent) Security package.
"""

from __future__ import annotations

import pathlib
import sys
import types

# Repo layout: <root>/Src/wiregate/tests/conftest.py
_THIS = pathlib.Path(__file__).resolve()
_WIREGATE = _THIS.parents[1]          # Src/wiregate
_MODULES = _WIREGATE / "modules"      # Src/wiregate/modules


def _placeholder_package(name: str, path: pathlib.Path) -> types.ModuleType:
    """Register (once) an empty namespace-style package in sys.modules.

    Setting ``__path__`` lets Python import real leaf submodules under this
    package without ever running the package's real ``__init__.py``.
    """
    if name in sys.modules:
        return sys.modules[name]
    mod = types.ModuleType(name)
    mod.__path__ = [str(path)]
    mod.__package__ = name
    sys.modules[name] = mod
    return mod


# Placeholder package tree — mirrors the real directory layout so relative
# imports between leaf modules (e.g. Security.Validation -> ..DataBase.Validation)
# resolve to the real files, not the heavy aggregators.
_placeholder_package("wiregate", _WIREGATE)
_placeholder_package("wiregate.modules", _MODULES)
_placeholder_package("wiregate.modules.DataBase", _MODULES / "DataBase")
_placeholder_package("wiregate.modules.Utilities", _MODULES / "Utilities")

# Stub the Security package with just the two symbols Helpers.py imports at
# module top-level.  The stubs are never called by the unit tests (the tests
# only touch pure functions), but they must exist for the import to succeed.
_security_stub = _placeholder_package("wiregate.modules.Security", _MODULES / "Security")


def _unavailable(*_args, **_kwargs):  # pragma: no cover - defensive stub
    return {"success": False, "stdout": "", "stderr": "stub: command execution unavailable in unit tests"}


if not hasattr(_security_stub, "execute_wg_command"):
    _security_stub.execute_wg_command = _unavailable
if not hasattr(_security_stub, "execute_secure_command"):
    _security_stub.execute_secure_command = _unavailable
