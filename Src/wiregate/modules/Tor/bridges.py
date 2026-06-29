"""
BridgeDB fetch + torrc rewrite helpers for Tor pluggable transports.

Keeps the bridge-line manipulation (which is shared between the plugin-update
and bridge-refresh flows) in one place so the route handlers stay declarative.
"""
import re
import asyncio
import requests

from .constants import BRIDGEDB_URLS, SNOWFLAKE_BRIDGES
from .service import TorError


async def fetch_bridges(plugin: str) -> list:
    """Fetch fresh bridge lines from BridgeDB for the given transport.

    `requests` is blocking, so the fetch is offloaded to a worker thread to
    avoid stalling the asyncio event loop for ~15s. Raises :class:`TorError` for
    a transport without a BridgeDB endpoint (e.g. snowflake).
    """
    url = BRIDGEDB_URLS.get(plugin)
    if url is None:
        raise TorError("Invalid plugin type for bridge refresh")

    response = await asyncio.to_thread(requests.get, url, timeout=15)
    if plugin == 'webtunnel':
        return re.findall(r'(webtunnel [^<]*)<br/>', response.text)
    # obfs4: BridgeDB HTML-escapes the '+' in cert= parameters.
    bridges = re.findall(r'(obfs4 [^<]*)<br/>', response.text)
    return [bridge.replace('&#43;', '+') for bridge in bridges]


def apply_bridges(config_lines: list, bridges: list) -> list:
    """Return config lines with old Bridge lines replaced and UseBridges enabled."""
    new_config = [line for line in config_lines if not line.startswith('Bridge')]
    if not any('UseBridges 1' in line for line in new_config):
        new_config.append('UseBridges 1\n')
    for bridge in bridges:
        new_config.append(f'Bridge {bridge}\n')
    return new_config


def rebuild_plugin_config(config_text: str, plugin: str, use_bridges: bool) -> list:
    """Rebuild torrc lines for a plugin change.

    Strips the existing Bridge / UseBridges / ClientTransportPlugin lines while
    *preserving* everything else -- crucially vanguards' HSLayer2Nodes /
    HSLayer3Nodes / NumEntryGuards / NumDirectoryGuards directives, which is why
    the caller must pass the *live* config text. Snowflake gets its static
    bridge lines since it has no BridgeDB transport.
    """
    config_lines = config_text.splitlines(keepends=True)
    new_config = [
        line for line in config_lines
        if not line.startswith('Bridge')
        and not line.startswith('UseBridges')
        and not line.startswith('ClientTransportPlugin')
    ]

    new_config.append(
        f"ClientTransportPlugin {plugin} exec /usr/local/bin/{plugin}\n"
    )

    if use_bridges:
        new_config.insert(0, "UseBridges 1\n")
        if plugin == 'snowflake':
            new_config.extend(SNOWFLAKE_BRIDGES)

    return new_config
