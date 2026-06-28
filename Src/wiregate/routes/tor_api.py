"""
FastAPI Tor Router

Thin route handlers that delegate to the modules.Tor package (constants /
service / bridges). The handlers own only HTTP concerns: request parsing,
mapping service results to StandardResponse, and preserving the existing
client-facing messages.
"""
import asyncio
import logging
from fastapi import APIRouter, Query, Depends
from typing import Dict, Any

from ..models.responses import StandardResponse
from ..models.requests import (
    TorConfigUpdate,
    TorPluginUpdate,
    TorProcessControl,
    TorBridgeRefresh,
    TorLogClear,
)
from ..modules.Security.RouteDependencies import require_authentication
from ..modules.Tor import service, bridges
from ..modules.Tor.constants import TOR_PLUGINS
from ..modules.Tor.service import TorError

logger = logging.getLogger('wiregate')

router = APIRouter()


@router.get('/tor/config', response_model=StandardResponse)
async def get_tor_config(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get Tor configuration files.

    Returns the *live* `/etc/tor/{torrc,dnstorrc}` content so the operator sees
    what Tor is actually running, including vanguards' SAVECONF-applied
    HSLayer2Nodes / HSLayer3Nodes / NumEntryGuards / NumDirectoryGuards
    directives. The staged input templates are also returned under `templates`;
    existing UI code continues to read `configs`.
    """
    try:
        configs = {}
        templates = {}

        for cfg_type in ('main', 'dns'):
            try:
                configs[cfg_type] = await asyncio.to_thread(service.read_live_config, cfg_type)
                logger.debug(f"Read {len(configs[cfg_type])} bytes of live {cfg_type} config")
            except Exception as e:
                # read_live_config already falls back to the stage file on most
                # errors; this catch-all just guarantees a missing entry rather
                # than a 500 if something genuinely unexpected happens.
                logger.error(f"Failed to read live {cfg_type} torrc: {e}")
                configs[cfg_type] = ''

        # Also expose the staged input templates. Read errors here must not break
        # the live-config view above, so they are swallowed.
        for cfg_type in ('main', 'dns'):
            try:
                template = await asyncio.to_thread(service.read_stage_template, cfg_type)
                if template:
                    templates[cfg_type] = template
            except OSError as e:
                logger.debug(f"Could not read {cfg_type} template: {e}")

        plugins = {
            cfg_type: service.detect_plugin(configs.get(cfg_type, ''))
            for cfg_type in ('main', 'dns')
        }
        logger.debug(f"Detected plugins: {plugins}")

        return StandardResponse(
            status=True,
            data={'configs': configs, 'templates': templates, 'plugins': plugins}
        )
    except Exception as e:
        logger.error(f"Error reading Tor config: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to load Tor configurations: {str(e)}"
        )


@router.get('/tor/plugins', response_model=StandardResponse)
async def get_tor_plugins(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get available Tor plugins"""
    try:
        return StandardResponse(status=True, data={'plugins': list(TOR_PLUGINS)})
    except Exception as e:
        logger.debug(f"Error getting plugins: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to get available plugins: {str(e)}",
            data={'plugins': list(TOR_PLUGINS)}
        )


@router.post('/tor/config/update', response_model=StandardResponse)
async def update_tor_config(
    config_update: TorConfigUpdate,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update Tor configuration"""
    try:
        if not config_update.content:
            return StandardResponse(
                status=False,
                message="No configuration content provided"
            )

        config_type = config_update.type

        try:
            await asyncio.to_thread(
                service.save_config, config_type, config_update.content, backup=True,
            )
        except RuntimeError as e:
            return StandardResponse(
                status=False,
                message=f"Failed to publish Tor configuration: {str(e)}"
            )

        if not await asyncio.to_thread(service.reload_config, config_type):
            return StandardResponse(
                status=False,
                message="Failed to restart Tor process"
            )

        return StandardResponse(
            status=True,
            message="Configuration updated successfully"
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update configuration: {str(e)}"
        )


@router.post('/tor/plugin/update', response_model=StandardResponse)
async def update_tor_plugin(
    plugin_update: TorPluginUpdate,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update Tor plugin.

    Reads from the *live* torrc (not the staged template) so vanguards'
    SETCONF/SAVECONF additions survive the plugin change instead of being
    silently dropped until the next full container restart.
    """
    try:
        config_type = plugin_update.configType
        config_text = await asyncio.to_thread(service.read_live_config, config_type)
        new_config = bridges.rebuild_plugin_config(
            config_text, plugin_update.plugin, plugin_update.useBridges
        )

        try:
            await asyncio.to_thread(service.save_config, config_type, ''.join(new_config))
        except RuntimeError as e:
            return StandardResponse(
                status=False,
                message=f"Failed to publish Tor configuration: {str(e)}"
            )

        return StandardResponse(
            status=True,
            message="Configuration updated successfully",
            data={'config': ''.join(new_config)}
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update configuration: {str(e)}"
        )


@router.post('/tor/bridges/refresh', response_model=StandardResponse)
async def refresh_tor_bridges(
    refresh_data: TorBridgeRefresh,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Refresh Tor bridges from BridgeDB.

    Reads from the live torrc so vanguards' HSLayer2Nodes / HSLayer3Nodes /
    NumEntryGuards / NumDirectoryGuards lines survive a bridge refresh.
    """
    try:
        plugin = refresh_data.plugin
        config_type = refresh_data.configType

        if config_type not in ('main', 'dns'):
            return StandardResponse(
                status=False,
                message="Invalid configType: must be 'main' or 'dns'"
            )

        if not plugin:
            return StandardResponse(
                status=False,
                message="No plugin specified"
            )

        live_text = await asyncio.to_thread(service.read_live_config, config_type)
        bridge_lines = await bridges.fetch_bridges(plugin)

        if not bridge_lines:
            return StandardResponse(
                status=False,
                message="No bridges found"
            )

        new_config = bridges.apply_bridges(live_text.splitlines(keepends=True), bridge_lines)

        try:
            await asyncio.to_thread(service.save_config, config_type, ''.join(new_config))
        except RuntimeError as e:
            return StandardResponse(
                status=False,
                message=f"Failed to publish Tor configuration: {str(e)}"
            )

        return StandardResponse(
            status=True,
            message="Bridges refreshed successfully",
            data={'config': ''.join(new_config)}
        )
    except TorError as e:
        return StandardResponse(status=False, message=str(e))
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to refresh bridges: {str(e)}"
        )


@router.post('/tor/process/control', response_model=StandardResponse)
async def control_tor_process(
    control_data: TorProcessControl,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Control Tor process (start/stop)"""
    logger.info(
        "Tor process control requested: action=%s configType=%s",
        control_data.action, control_data.configType,
    )
    try:
        result = await asyncio.to_thread(
            service.control_process, control_data.action, control_data.configType,
        )

        if result['success']:
            logger.debug(
                "%sed Tor process for %s configuration",
                control_data.action.capitalize(), control_data.configType,
            )
            return StandardResponse(
                status=True,
                message=f"Tor process {control_data.action}ed successfully",
                data={'action': control_data.action, 'configType': control_data.configType}
            )

        # start/stop are idempotent: if Tor is already in the requested state
        # (e.g. "stop" when no daemon is running), torflux returns a non-zero rc
        # but the goal is already met — treat that as success rather than an
        # error, so a no-op stop on an idle instance doesn't log spurious errors.
        try:
            running = (await asyncio.to_thread(service.get_process_status)).get(
                control_data.configType, False,
            )
        except Exception:
            running = None
        if control_data.action == 'stop' and running is False:
            logger.info("Tor (%s) already stopped; stop is a no-op", control_data.configType)
            return StandardResponse(
                status=True,
                message="Tor process stopped successfully",
                data={'action': control_data.action, 'configType': control_data.configType}
            )
        if control_data.action == 'start' and running is True:
            logger.info("Tor (%s) already running; start is a no-op", control_data.configType)
            return StandardResponse(
                status=True,
                message="Tor process started successfully",
                data={'action': control_data.action, 'configType': control_data.configType}
            )

        error_msg = f"Failed to {control_data.action} Tor: {result.get('stderr', '')}"
        logger.error("%s (rc=%s)", error_msg, result.get('returncode'))
        return StandardResponse(status=False, message=error_msg)

    except Exception as e:
        error_msg = f"Failed to control Tor process: {str(e)}"
        logger.exception(error_msg)
        return StandardResponse(status=False, message=error_msg)


@router.get('/tor/process/status', response_model=StandardResponse)
async def get_tor_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get Tor process status"""
    try:
        return StandardResponse(status=True, data=await asyncio.to_thread(service.get_process_status))
    except Exception as e:
        logger.debug(f"Error getting Tor status: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to get Tor status: {str(e)}"
        )


@router.get('/tor/logs/files', response_model=StandardResponse)
async def get_tor_log_files(
    configType: str = Query(default='main', description="Config type (main/dns)"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get list of Tor log files"""
    try:
        return StandardResponse(
            status=True,
            data={'files': await asyncio.to_thread(service.list_log_files, configType)},
        )
    except Exception as e:
        logger.debug(f"Error getting log files: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to get log files: {str(e)}"
        )


@router.get('/tor/logs', response_model=StandardResponse)
async def get_tor_logs(
    configType: str = Query(default='main', description="Config type (main/dns)"),
    lines: int = Query(default=100, ge=1, le=5000, description="Number of lines to retrieve"),
    file: str = Query(default='', description="Log file name"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get Tor logs"""
    try:
        content = await asyncio.to_thread(service.read_logs, configType, lines, file)
        return StandardResponse(status=True, data={'content': content})
    except TorError as e:
        return StandardResponse(status=False, message=str(e))
    except Exception as e:
        logger.debug(f"Error getting logs: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to get logs: {str(e)}"
        )


@router.post('/tor/logs/clear', response_model=StandardResponse)
async def clear_tor_logs(
    clear_data: TorLogClear,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Clear Tor logs"""
    try:
        await asyncio.to_thread(service.clear_logs, clear_data.configType, clear_data.file)
        return StandardResponse(
            status=True,
            message="Log file cleared successfully"
        )
    except TorError as e:
        return StandardResponse(status=False, message=str(e))
    except Exception as e:
        logger.debug(f"Error clearing logs: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Failed to clear logs: {str(e)}"
        )
