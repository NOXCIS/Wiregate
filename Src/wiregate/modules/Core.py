"""Core module facade — re-exports split submodules.

Existing imports such as ``from wiregate.modules.Core import Configurations`` must
keep working while Core.py is split across wiregate.modules.core.*.
"""

from .DashboardConfig import DashboardConfig
from .core.configuration import Configuration
from .core.peer import Peer
from .core.registry import Configurations
from .core.bootstrap import (
    cleanup_orphaned_configurations,
    InitWireguardConfigurationsList,
    refresh_all_public_keys,
    InitRateLimits,
    InitTlsPipeServers,
    StopAllTlsPipeServers,
)
from .core.traffic_monitor import WireGuardTrafficMonitor, TRAFFIC_MONITOR

__all__ = [
    "DashboardConfig",
    "Configuration",
    "Peer",
    "Configurations",
    "cleanup_orphaned_configurations",
    "InitWireguardConfigurationsList",
    "refresh_all_public_keys",
    "InitRateLimits",
    "InitTlsPipeServers",
    "StopAllTlsPipeServers",
    "WireGuardTrafficMonitor",
    "TRAFFIC_MONITOR",
]
