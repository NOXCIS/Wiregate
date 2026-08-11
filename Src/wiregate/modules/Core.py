"""Core module facade — re-exports split submodules.

Existing imports such as ``from wiregate.modules.Core import Configurations`` must
keep working while Core.py is split across wiregate.modules.CORE.*.
"""

from .Config.DashboardConfig import DashboardConfig
from .CORE.Configuration import Configuration
from .CORE.Peer import Peer
from .CORE.Registry import (
    Configurations,
    try_register_configuration,
    register_configuration,
    unregister_configuration,
    check_configuration_duplicates,
    rebuild_configuration_indexes,
    update_configuration_indexes,
)
from .CORE.Bootstrap import (
    cleanup_orphaned_configurations,
    InitWireguardConfigurationsList,
    refresh_all_public_keys,
    InitRateLimits,
    InitTlsPipeServers,
    StopAllTlsPipeServers,
    InitCloudflareTunnels,
    StopCloudflared,
)
from .CORE.TrafficMonitor import WireGuardTrafficMonitor, TRAFFIC_MONITOR

__all__ = [
    "DashboardConfig",
    "Configuration",
    "Peer",
    "Configurations",
    "try_register_configuration",
    "register_configuration",
    "unregister_configuration",
    "check_configuration_duplicates",
    "rebuild_configuration_indexes",
    "update_configuration_indexes",
    "cleanup_orphaned_configurations",
    "InitWireguardConfigurationsList",
    "refresh_all_public_keys",
    "InitRateLimits",
    "InitTlsPipeServers",
    "StopAllTlsPipeServers",
    "InitCloudflareTunnels",
    "StopCloudflared",
    "WireGuardTrafficMonitor",
    "TRAFFIC_MONITOR",
]
