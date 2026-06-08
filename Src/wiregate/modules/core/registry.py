"""Global in-memory WireGuard configuration registry."""
from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .configuration import Configuration

Configurations: dict[str, Configuration] = {}
