"""
Dashboard Configuration and API Key Management endpoints.

Extracted from core_api.py: lines 1260-1479.
"""
import logging
from datetime import datetime
from typing import Dict, Any

from fastapi import APIRouter, Query, Depends

from ...models.responses import StandardResponse
from ...models.requests import DashboardConfigUpdate
from ...modules.Core import DashboardConfig, Configurations, InitWireguardConfigurationsList
from ...modules.Security.fastapi_dependencies import require_authentication
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# Dashboard Configuration
# ============================================================================

@router.get('/getDashboardConfiguration', response_model=StandardResponse)
async def get_dashboard_configuration(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get dashboard configuration"""
    return StandardResponse(status=True, data=DashboardConfig.toJson())


@router.post('/updateDashboardConfigurationItem', response_model=StandardResponse)
async def update_dashboard_configuration_item(
    update_data: DashboardConfigUpdate,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update a dashboard configuration item"""
    valid, msg = DashboardConfig.SetConfig(
        update_data.section,
        update_data.key,
        update_data.value
    )
    
    if not valid:
        return StandardResponse(status=False, message=msg)
    
    if update_data.section == "Server":
        if update_data.key == 'wg_conf_path':
            Configurations.clear()
            await InitWireguardConfigurationsList()
    
    return StandardResponse(
        status=True,
        data=DashboardConfig.GetConfig(update_data.section, update_data.key)[1]
    )


@router.get('/getDashboardAPIKeys', response_model=StandardResponse)
async def get_dashboard_api_keys(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get dashboard API keys (only key prefixes shown - full keys are hashed).
    
    Keys are stored as bcrypt hashes for security. Only the key prefix (first 8 chars)
    is available for display. Full keys are shown only once at creation time.
    """
    logger.debug(f"[getDashboardAPIKeys] Request received from user: {user.get('username', 'unknown')}")
    if DashboardConfig.GetConfig('Server', 'dashboard_api_key')[1]:
        # Refresh API keys from database to ensure we have the latest
        DashboardConfig.DashboardAPIKeys = await DashboardConfig._api_key_manager._get_api_keys()
        logger.debug(f"[getDashboardAPIKeys] Found {len(DashboardConfig.DashboardAPIKeys)} API keys")
        
        # Return key data (toJson already returns KeyId as 'Key' for frontend compatibility)
        keys_data = [key.toJson() for key in DashboardConfig.DashboardAPIKeys]
        
        logger.debug(f"[getDashboardAPIKeys] Returning {len(keys_data)} keys (showing prefixes only)")
        return StandardResponse(
            status=True,
            data=keys_data
        )
    logger.warning("[getDashboardAPIKeys] API Keys function is disabled")
    return StandardResponse(
        status=False,
        message="WGDashboard API Keys function is disabled"
    )


@router.post('/newDashboardAPIKey', response_model=StandardResponse)
@handle_errors("Error creating dashboard API key")
async def new_dashboard_api_key(
    key_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Create a new dashboard API key.
    
    The full key is returned only once in the response message.
    It is stored as a bcrypt hash and cannot be retrieved again.
    """
    logger.debug(f"[newDashboardAPIKey] Request received from user: {user.get('username', 'unknown')}")
    logger.debug(f"[newDashboardAPIKey] Request data: {key_data}")
    
    if DashboardConfig.GetConfig('Server', 'dashboard_api_key')[1]:
        if key_data.get('neverExpire'):
            expiredAt = None
            logger.debug("[newDashboardAPIKey] Creating API key with no expiration")
        else:
            # Convert datetime to string format for database storage
            expiredAt = datetime.strptime(key_data['ExpiredAt'], '%Y-%m-%d %H:%M:%S').strftime('%Y-%m-%d %H:%M:%S')
            logger.debug(f"[newDashboardAPIKey] Creating API key with expiration: {expiredAt}")
        
        logger.debug("[newDashboardAPIKey] Calling create_api_key...")
        new_key_value = await DashboardConfig._api_key_manager.create_api_key(expiredAt)
        new_key_prefix = new_key_value[:8]  # First 8 chars used as KeyId
        logger.debug(f"[newDashboardAPIKey] API key created with prefix: {new_key_prefix}")
        
        # Refresh to ensure we have the latest
        DashboardConfig.DashboardAPIKeys = await DashboardConfig._api_key_manager._get_api_keys()
        
        # Return all keys - mark the new one specially
        keys_data = []
        for key in DashboardConfig.DashboardAPIKeys:
            key_json = key.toJson()
            # Mark the newly created key so frontend knows to show full value from message
            if key.KeyId == new_key_prefix:
                key_json['_isNew'] = True
                key_json['Key'] = new_key_value  # Show full key for the new one
            keys_data.append(key_json)
        
        logger.debug(f"[newDashboardAPIKey] Returning {len(keys_data)} keys (1 new with full value)")
        
        return StandardResponse(
            status=True,
            data=keys_data,
            message=new_key_value  # Include the new key in message for one-time display
        )
    
    logger.warning("[newDashboardAPIKey] API Keys function is disabled")
    return StandardResponse(
        status=False,
        message="Dashboard API Keys function is disabled"
    )


@router.post('/deleteDashboardAPIKey', response_model=StandardResponse)
@handle_errors("Error deleting dashboard API key")
async def delete_dashboard_api_key(
    key_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Delete a dashboard API key by its KeyId (prefix).
    
    The frontend sends the key prefix (KeyId) which is used to identify the key to delete.
    """
    logger.debug(f"[deleteDashboardAPIKey] Request received from user: {user.get('username', 'unknown')}")
    logger.debug(f"[deleteDashboardAPIKey] Request data: {key_data}")
    
    if DashboardConfig.GetConfig('Server', 'dashboard_api_key')[1]:
        key_id = key_data.get('Key')  # Frontend sends the key prefix as 'Key'
        logger.debug(f"[deleteDashboardAPIKey] Attempting to delete key with KeyId: {key_id}")
        
        if not key_id:
            logger.warning("[deleteDashboardAPIKey] No key provided in request")
            return StandardResponse(
                status=False,
                message="API key identifier is required"
            )
        
        # Refresh API keys from database before checking
        DashboardConfig.DashboardAPIKeys = await DashboardConfig._api_key_manager._get_api_keys()
        logger.debug(f"[deleteDashboardAPIKey] Current API keys count: {len(DashboardConfig.DashboardAPIKeys)}")
        
        # Find the key by KeyId (prefix)
        # The key_id could be the full prefix or the first 8 chars of a longer value
        key_prefix = key_id[:8] if len(key_id) >= 8 else key_id
        key_found = False
        matched_key_id = None
        
        for k in DashboardConfig.DashboardAPIKeys:
            if k.KeyId == key_prefix or k.KeyId.startswith(key_prefix):
                key_found = True
                matched_key_id = k.KeyId
                break
        
        if key_found:
            logger.debug(f"[deleteDashboardAPIKey] Key found with KeyId: {matched_key_id}, deleting...")
            await DashboardConfig.deleteAPIKey(matched_key_id)
            logger.debug(f"[deleteDashboardAPIKey] Key deleted. Refreshing list...")
            
            # Refresh to ensure we have the latest
            DashboardConfig.DashboardAPIKeys = await DashboardConfig._api_key_manager._get_api_keys()
            
            # Return remaining keys
            keys_data = [api_key.toJson() for api_key in DashboardConfig.DashboardAPIKeys]
            logger.debug(f"[deleteDashboardAPIKey] Successfully deleted. Remaining keys: {len(keys_data)}")
            
            return StandardResponse(
                status=True,
                data=keys_data
            )
        else:
            logger.warning(f"[deleteDashboardAPIKey] Key not found with KeyId: {key_prefix}")
            return StandardResponse(
                status=False,
                message="API key not found"
            )
    
    logger.warning("[deleteDashboardAPIKey] API Keys function is disabled")
    return StandardResponse(
        status=False,
        message="Dashboard API Keys function is disabled"
    )


@router.get('/getDashboardTheme', response_model=StandardResponse)
async def get_dashboard_theme():
    """Get dashboard theme (public endpoint)"""
    theme = DashboardConfig.GetConfig("Server", "dashboard_theme")[1]
    return StandardResponse(status=True, data=theme)


@router.get('/getDashboardVersion', response_model=StandardResponse)
async def get_dashboard_version():
    """Get dashboard version (public endpoint)"""
    version = DashboardConfig.GetConfig("Server", "version")[1]
    return StandardResponse(status=True, data=version)


@router.get('/getDashboardProto', response_model=StandardResponse)
async def get_dashboard_proto():
    """Get dashboard protocol (public endpoint)"""
    protocol = DashboardConfig.GetConfig("Server", "protocol")[1]
    return StandardResponse(status=True, data=protocol)
