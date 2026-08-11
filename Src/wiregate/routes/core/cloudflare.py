"""
Cloudflare Zero Trust Tunnel API endpoints.

Exposes dashboard-managed Cloudflare tunnels that front wg-tcp-tunnel routes:

* ``POST /api/cloudflare/tunnel/enable/{configName}`` — ensure the wg-tcp-tunnel
  server (bound to 127.0.0.1 so the raw TCP port is only reachable through
  Cloudflare), provision the tunnel + public hostname, run cloudflared.
* ``POST /api/cloudflare/tunnel/disable/{configName}`` — remove the hostname
  and stop cloudflared when no routes remain.
* ``GET /api/cloudflare/tunnel/status`` — routes, cloudflared process state.
* ``GET/POST /api/cloudflare/settings`` — account/zone/token configuration;
  secrets are stored Fernet-encrypted (CF_ENC_KEY) and never returned.
* ``POST /api/cloudflare/verify`` — check the API token against
  GET /user/tokens/verify.
"""
import logging
import os
from typing import Any, Dict, Optional

from fastapi import APIRouter, Depends

from ...models.responses import StandardResponse
from ...modules.Core import Configurations
from ...modules.Security.RouteDependencies import require_authentication
from ...modules.Utilities.CloudflareTunnelManager import (
    CloudflareApiError,
    _load_settings_file,
    _resolve_account_id,
    _resolve_api_token,
    _resolve_zone,
    _save_settings_file,
    encrypt_secret,
    get_cloudflare_manager,
)
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


def _masked(value: Optional[str]) -> str:
    """Mask stored secrets for API responses (length hint only)."""
    if not value:
        return ""
    return f"••••{value[-4:]}"


@router.post('/cloudflare/tunnel/enable/{configName}', response_model=StandardResponse)
@handle_errors("Failed to enable Cloudflare tunnel")
async def enable_cloudflare_tunnel(
    configName: str,
    config: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """
    Enable a Cloudflare tunnel fronting a wg-tcp-tunnel route.

    Body options:
        hostname: public hostname (defaults to <config>.<zone>)
        zone:     zone/domain (defaults to CF_ZONE_ID)
        tcp_port: wg-tcp-tunnel TCP port to front (required if the route
                  does not exist yet)
        managed:  'api' (default) or 'token'
        tunnel_token: token for managed='token'
        service_token_id: Access service-token id (optional; emitted in peer
                          configs so clients can authenticate natively)
    """
    manager = get_cloudflare_manager()

    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message=f"Configuration {configName} not found"
        )

    from ...modules.Utilities.WgTcpTunnelManager import get_wgtcptunnel_manager

    wg_manager = get_wgtcptunnel_manager()
    tcp_port = config.get('tcp_port')
    existing = wg_manager.get_route(configName)
    if existing is None:
        if tcp_port is None:
            return StandardResponse(
                status=False,
                message="tcp_port is required because this configuration has no "
                        "wg-tcp-tunnel route yet"
            )
        # CF-fronted servers bind loopback only — the raw TCP port must not be
        # publicly reachable, only via the Cloudflare carrier.
        wg_config = Configurations.get(configName)
        wireguard_port = int(wg_config.ListenPort) if wg_config.ListenPort else 51820
        result = await wg_manager.enable(
            configName, int(tcp_port), wireguard_port,
            use_websocket=False, bind_address='127.0.0.1'
        )
        if not result.get('success'):
            return StandardResponse(
                status=False,
                message=result.get('error', 'Failed to enable wg-tcp-tunnel route')
            )
    else:
        tcp_port = tcp_port or existing.tcp_port
        if existing.tcp_port and tcp_port != existing.tcp_port:
            # The route already exists on another port; keep its port.
            tcp_port = existing.tcp_port

    result = await manager.enable(
        configName,
        hostname=config.get('hostname'),
        zone=config.get('zone'),
        service_port=int(tcp_port),
        managed=config.get('managed', 'api'),
        tunnel_name=config.get('tunnel_name'),
        tunnel_token=config.get('tunnel_token'),
        service_token_id=config.get('service_token_id'),
    )

    if result.get('success'):
        return StandardResponse(
            status=True,
            message=f"Cloudflare tunnel enabled for {configName}",
            data={
                'hostname': result.get('hostname'),
                'tunnel_id': result.get('tunnel_id'),
                'managed': result.get('managed'),
            }
        )
    return StandardResponse(
        status=False,
        message=result.get('error', 'Failed to enable Cloudflare tunnel')
    )


@router.post('/cloudflare/tunnel/disable/{configName}', response_model=StandardResponse)
@handle_errors("Failed to disable Cloudflare tunnel")
async def disable_cloudflare_tunnel(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Disable the Cloudflare tunnel for a configuration."""
    manager = get_cloudflare_manager()
    result = await manager.disable(configName)
    if result.get('success'):
        return StandardResponse(
            status=True,
            message=result.get('message', f"Cloudflare tunnel disabled for {configName}"),
            data=result
        )
    return StandardResponse(
        status=False,
        message=result.get('error', 'Failed to disable Cloudflare tunnel')
    )


@router.get('/cloudflare/tunnel/status', response_model=StandardResponse)
@handle_errors("Failed to get Cloudflare tunnel status")
async def get_cloudflare_tunnel_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get Cloudflare tunnel routes and cloudflared process status."""
    manager = get_cloudflare_manager()
    return StandardResponse(status=True, data=manager.get_status())


@router.get('/cloudflare/settings', response_model=StandardResponse)
@handle_errors("Failed to get Cloudflare settings")
async def get_cloudflare_settings(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get Cloudflare integration settings (secrets masked)."""
    data = _load_settings_file()
    env_token = _resolve_api_token()
    return StandardResponse(
        status=True,
        data={
            'account_id': _resolve_account_id(),
            'zone': _resolve_zone(),
            'api_token': _masked(data.get('api_token_enc')) or _masked(env_token),
            'api_token_from_env': bool(env_token and not data.get('api_token_enc')),
            'encryption_configured': bool(data.get('api_token_enc') or _resolve_api_token()),
            'tunnel_token_from_env': bool(os.environ.get('CF_TUNNEL_TOKEN')),
        }
    )


@router.post('/cloudflare/settings', response_model=StandardResponse)
@handle_errors("Failed to save Cloudflare settings")
async def save_cloudflare_settings(
    config: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """
    Save Cloudflare integration settings.

    ``api_token`` is Fernet-encrypted at rest with the key derived from
    ``CF_ENC_KEY`` and is never returned by any endpoint. Pass an empty
    string to keep the existing value; pass null to clear it. Setting the
    token via the UI requires ``CF_ENC_KEY`` to be configured in .env.
    """
    data = _load_settings_file()
    api_token = config.get('api_token')
    if api_token is not None and api_token != "":
        encrypted = encrypt_secret(api_token)
        if encrypted is None:
            return StandardResponse(
                status=False,
                message="Cannot store the API token: set CF_ENC_KEY in .env to enable "
                        "at-rest encryption (or set CF_API_TOKEN there directly)"
            )
        data['api_token_enc'] = encrypted
    elif "api_token" in config and api_token is None:
        # Explicit null clears the stored token; an empty string keeps it.
        data.pop('api_token_enc', None)

    if config.get('account_id') is not None:
        data['account_id'] = config['account_id'] or None
    if config.get('zone') is not None:
        data['zone'] = config['zone'] or None

    _save_settings_file(data)
    return StandardResponse(
        status=True,
        message="Cloudflare settings saved",
        data={
            'account_id': data.get('account_id'),
            'zone': data.get('zone'),
            'api_token': _masked(data.get('api_token_enc')),
        }
    )


@router.post('/cloudflare/verify', response_model=StandardResponse)
@handle_errors("Failed to verify Cloudflare credentials")
async def verify_cloudflare_credentials(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Verify the configured Cloudflare API token and report its scope."""
    manager = get_cloudflare_manager()
    api = manager._get_api()
    if api is None:
        return StandardResponse(
            status=False,
            message="No Cloudflare API token configured (CF_API_TOKEN or dashboard settings)"
        )
    try:
        info = await api.verify_token()
        missing = []
        if not manager.get_status().get('account_id'):
            missing.append('CF_ACCOUNT_ID')
        if not manager.get_status().get('zone'):
            missing.append('CF_ZONE_ID')
        return StandardResponse(
            status=True,
            message="Cloudflare API token valid" + (f" — missing: {', '.join(missing)}" if missing else ""),
            data=info
        )
    except CloudflareApiError as e:
        return StandardResponse(
            status=False,
            message=str(e)
        )
