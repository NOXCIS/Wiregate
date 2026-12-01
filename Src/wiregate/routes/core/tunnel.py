"""
WgTcpTunnel API endpoints.

Extracted from core_api.py: lines 2440-2591.
"""
import logging
from typing import Dict, Any, Optional

from fastapi import APIRouter, Depends

from ...models.responses import StandardResponse
from ...modules.Core import Configurations
from ...modules.Security.RouteDependencies import require_authentication
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# WgTcpTunnel API Endpoints
# ============================================================================

@router.post('/wgtcptunnel/enable/{configName}', response_model=StandardResponse)
@handle_errors("Failed to enable wg-tcp-tunnel")
async def enable_wgtcptunnel(
    configName: str,
    config: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """
    Enable wg-tcp-tunnel for a WireGuard configuration.
    
    This creates a TCP-to-UDP tunnel that forwards TCP traffic to WireGuard.
    Supports optional TLS encryption when certificate paths are provided.
    """
    from ...modules.Utilities.WgTcpTunnelManager import enable_wgtcptunnel as enable_tunnel
    from ...modules.Security.Validation import validate_filename

    ok, err = validate_filename(f"{configName}.conf")
    if not ok:
        return StandardResponse(status=False, message=f"Invalid configuration name: {err}")
    
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message=f"Configuration {configName} not found"
        )
    
    wg_config = Configurations.get(configName)
    # Configuration object has ListenPort as an attribute, not a dict
    wireguard_port = int(wg_config.ListenPort) if wg_config.ListenPort else 51820
    
    tcp_port = config.get('tcp_port')
    if tcp_port is None:
        # Default to 443 if not specified
        tcp_port = 443
    
    # Use wireguard_port from request if provided, otherwise use config's ListenPort
    wireguard_port = config.get('wireguard_port', wireguard_port)
    
    # Get optional connection management settings
    max_connections = config.get('max_connections')
    max_queue_size = config.get('max_queue_size')
    
    # Get WebSocket transport mode setting
    use_websocket = config.get('use_websocket', False)
    
    # Get TLS settings
    use_tls = config.get('use_tls', False)
    tls_cert_path = config.get('tls_cert_path')
    tls_key_path = config.get('tls_key_path')
    tls_ca_path = config.get('tls_ca_path')
    
    # Get multithreading settings
    thread_count = config.get('thread_count')
    cpu_affinity = config.get('cpu_affinity')
    
    result = await enable_tunnel(
        configName, 
        int(tcp_port), 
        int(wireguard_port),
        max_connections=int(max_connections) if max_connections is not None else None,
        max_queue_size=int(max_queue_size) if max_queue_size is not None else None,
        use_websocket=bool(use_websocket),
        use_tls=bool(use_tls),
        tls_cert_path=tls_cert_path,
        tls_key_path=tls_key_path,
        tls_ca_path=tls_ca_path,
        thread_count=int(thread_count) if thread_count is not None else None,
        cpu_affinity=cpu_affinity
    )
    
    if result.get('success'):
        return StandardResponse(
            status=True,
            message=f"wg-tcp-tunnel enabled for {configName}",
            data=result
        )
    else:
        return StandardResponse(
            status=False,
            message=result.get('error', 'Failed to enable wg-tcp-tunnel')
        )


@router.post('/wgtcptunnel/disable/{configName}', response_model=StandardResponse)
@handle_errors("Failed to disable wg-tcp-tunnel")
async def disable_wgtcptunnel(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Disable wg-tcp-tunnel for a WireGuard configuration"""
    from ...modules.Utilities.WgTcpTunnelManager import disable_wgtcptunnel as disable_tunnel
    
    result = await disable_tunnel(configName)
    
    if result.get('success'):
        return StandardResponse(
            status=True,
            message=f"wg-tcp-tunnel disabled for {configName}",
            data=result
        )
    else:
        return StandardResponse(
            status=False,
            message=result.get('error', 'Failed to disable wg-tcp-tunnel')
        )


@router.get('/wgtcptunnel/status', response_model=StandardResponse)
@handle_errors("Failed to get wg-tcp-tunnel status")
async def get_wgtcptunnel_status(
    configName: Optional[str] = None,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get the status of wg-tcp-tunnel server(s)"""
    from ...modules.Utilities.WgTcpTunnelManager import get_wgtcptunnel_status as get_status
    
    status = get_status(configName)
    
    return StandardResponse(
        status=True,
        data=status
    )


@router.get('/wgtcptunnel/routes', response_model=StandardResponse)
@handle_errors("Failed to get wg-tcp-tunnel routes")
async def get_wgtcptunnel_routes(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get all configured wg-tcp-tunnel routes"""
    from ...modules.Utilities.WgTcpTunnelManager import get_wgtcptunnel_routes as get_routes
    
    routes = await get_routes()
    
    return StandardResponse(
        status=True,
        data=routes
    )
