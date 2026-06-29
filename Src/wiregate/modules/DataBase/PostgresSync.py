"""Backward-compatible re-export — implementation lives in ``Migrations.py``.

PyInstaller onefile builds failed to bundle this standalone module; colocating
``PostgresSyncMigrator`` with ``Migrations.py`` keeps scale-mode startup stable.
"""

from .Migrations import PostgresSyncMigrator

__all__ = ['PostgresSyncMigrator']
