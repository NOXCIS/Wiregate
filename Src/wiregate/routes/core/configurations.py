"""
Configuration Management endpoints — config CRUD, system status, SSE stream.

Extracted from core_api.py: lines 97-747, 1886-2101, 2102-2121.
"""
import os
import logging
import json
from datetime import datetime
import asyncio
import aiofiles
from typing import Dict, Any

from fastapi import APIRouter, Query, Depends
from fastapi.responses import StreamingResponse

from ...models.responses import StandardResponse
from ...modules.Core import (
    DashboardConfig, Configuration, Configurations,
    InitWireguardConfigurationsList
)
from ...modules.DataBase import sqlUpdate
from ...modules.Config import wgd_config_path
from ...modules.Utilities import (
    GenerateWireguardPrivateKey,
    get_backup_paths, RegexMatch
)
from ...modules.Security.fastapi_dependencies import require_authentication

from ._helpers import _is_safe_sql_statement, _get_cached_system_status
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# Configuration Management Endpoints
# ============================================================================

@router.get('/getConfigurations', response_model=StandardResponse)
async def get_configurations(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get all WireGuard configurations"""
    await InitWireguardConfigurationsList()
    
    # Process configurations in parallel for better performance
    async def process_config(config):
        return config.toJson()
    
    # Use asyncio.gather to process all configurations in parallel
    configs = await asyncio.gather(
        *[process_config(wc) for wc in Configurations.values()],
        return_exceptions=True
    )
    
    # Filter out any exceptions and log them
    valid_configs = []
    for i, config in enumerate(configs):
        if isinstance(config, Exception):
            logger.warning(f"Error processing configuration {i}: {config}")
        else:
            valid_configs.append(config)
    
    return StandardResponse(status=True, data=valid_configs)


@router.post('/refreshPublicKeys', response_model=StandardResponse)
@handle_errors("Error refreshing public keys")
async def refresh_public_keys(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Force refresh public keys for all configurations"""
    from ...modules.Core import refresh_all_public_keys
    refreshed_count = refresh_all_public_keys()
    return StandardResponse(
        status=True, 
        message=f"Refreshed public keys for {refreshed_count} configurations",
        data={"refreshed_count": refreshed_count}
    )


@router.post('/cleanupOrphanedConfigurations', response_model=StandardResponse)
@handle_errors("Error during orphaned configuration cleanup")
async def cleanup_orphaned_configurations(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Manually trigger cleanup of orphaned database configurations"""
    from ...modules.Core import cleanup_orphaned_configurations
    
    conf_path = DashboardConfig.GetConfig("Server", "wg_conf_path")[1]
    confs = os.listdir(conf_path)
    existing_config_files = set()
    
    for i in confs:
        if RegexMatch("^(.{1,}).(conf)$", i):
            existing_config_files.add(i.replace('.conf', ''))
    
    await cleanup_orphaned_configurations(existing_config_files)
    
    return StandardResponse(
        status=True,
        message="Orphaned configuration cleanup completed successfully"
    )


@router.post('/addConfiguration', response_model=StandardResponse)
async def add_configuration(
    config_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Add a new WireGuard configuration"""
    logger.debug(f"[API] Received addConfiguration - PrivateKey in data: {'PrivateKey' in config_data}")
    logger.debug(f"[API] Received addConfiguration request for: {config_data.get('ConfigurationName', 'UNKNOWN')}")
    logger.debug(f"[API] Full config_data received: {json.dumps({k: v for k, v in config_data.items() if k != 'PrivateKey'}, indent=2)}")
    logger.debug(f"[API] Protocol in request: {config_data.get('Protocol', 'NOT PROVIDED')}")
    logger.debug(f"[API] I1-I5 parameters present: I1={bool(config_data.get('I1'))}, I2={bool(config_data.get('I2'))}, I3={bool(config_data.get('I3'))}, I4={bool(config_data.get('I4'))}, I5={bool(config_data.get('I5'))}")
    
    required_keys = ["ConfigurationName", "Address", "ListenPort"]
    for key in required_keys:
        if key not in config_data:
            logger.warning(f"[API] Missing required key: {key}")
            return StandardResponse(
                status=False,
                message="Please provide all required parameters."
            )
    
    # Generate private key if not provided or empty
    private_key_value = config_data.get("PrivateKey", "")
    logger.debug(f"[API] Checking PrivateKey - empty: {not private_key_value or (isinstance(private_key_value, str) and private_key_value.strip() == '')}")
    if not private_key_value or (isinstance(private_key_value, str) and private_key_value.strip() == ""):
        logger.debug("[API] PrivateKey not provided or empty, generating new key")
        try:
            private_success, generated_private_key = GenerateWireguardPrivateKey()
            if not private_success:
                logger.error(f"[API] GenerateWireguardPrivateKey returned success=False")
                return StandardResponse(
                    status=False,
                    message="Failed to generate private key"
                )
            if not generated_private_key:
                logger.error(f"[API] GenerateWireguardPrivateKey returned None/empty key")
                return StandardResponse(
                    status=False,
                    message="Failed to generate private key"
                )
            config_data["PrivateKey"] = generated_private_key
            logger.debug(f"[API] Generated private key (length: {len(generated_private_key)})")
        except Exception as e:
            logger.error(f"[API] Exception generating private key: {e}", exc_info=True)
            return StandardResponse(
                status=False,
                message=f"Failed to generate private key: {str(e)}"
            )
    
    # Check duplicates
    for i in Configurations.values():
        if i.Name == config_data['ConfigurationName']:
            return StandardResponse(
                status=False,
                message=f"Already have a configuration with the name \"{config_data['ConfigurationName']}\"",
                data="ConfigurationName"
            )
        if str(i.ListenPort) == str(config_data["ListenPort"]):
            return StandardResponse(
                status=False,
                message=f"Already have a configuration with the port \"{config_data['ListenPort']}\"",
                data="ListenPort"
            )
        if i.Address == config_data["Address"]:
            return StandardResponse(
                status=False,
                message=f"Already have a configuration with the address \"{config_data['Address']}\"",
                data="Address"
            )
    
    # Create iptables directory
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    if not os.path.exists(iptables_dir):
        try:
            os.makedirs(iptables_dir)
        except Exception as e:
            return StandardResponse(
                status=False,
                message=f"Failed to create iptables directory: {str(e)}"
            )
    
    backup_mode = "Backup" in config_data
    
    if backup_mode:
        # Existing backup mode handling
        backup_filename = config_data["Backup"]
        
        # Validate backup filename to prevent path traversal
        from ...modules.validation import validate_filename
        is_valid, error_msg = validate_filename(backup_filename)
        if not is_valid:
            return StandardResponse(
                status=False,
                message=f"Invalid backup filename: {error_msg}"
            )
        
        # Additional path traversal check
        if '..' in backup_filename or os.path.isabs(backup_filename):
            return StandardResponse(
                status=False,
                message="Invalid backup filename: path traversal detected"
            )
        
        config_name = backup_filename.split("_")[0]
        backup_paths = get_backup_paths(config_name)
        backup_file = os.path.join(backup_paths['config_dir'], backup_filename)
        
        # Ensure resolved path is within allowed directory
        resolved_backup = os.path.abspath(backup_file)
        resolved_base = os.path.abspath(backup_paths['config_dir'])
        if not resolved_backup.startswith(resolved_base):
            return StandardResponse(
                status=False,
                message="Invalid backup filename: path outside allowed directory"
            )
        
        backup_redis = os.path.join(backup_paths['config_dir'], backup_filename.replace('.conf', '.redis'))
        backup_iptables = os.path.join(backup_paths['config_dir'], backup_filename.replace('.conf', '_iptables.json'))
        
        if not os.path.exists(backup_file):
            return StandardResponse(
                status=False,
                message="Backup configuration file does not exist"
            )
        
        # Copy configuration file
        try:
            wg_conf_path = os.path.join(
                DashboardConfig.GetConfig("Server", "wg_conf_path")[1],
                f'{config_data["ConfigurationName"]}.conf'
            )
            # Use async file copy
            async with aiofiles.open(backup_file, 'rb') as src:
                content = await src.read()
            async with aiofiles.open(wg_conf_path, 'wb') as dst:
                await dst.write(content)
        except Exception as e:
            return StandardResponse(
                status=False,
                message=f"Failed to copy configuration file: {str(e)}"
            )
        
        # Create and initialize configuration
        try:
            Configurations[config_data['ConfigurationName']] = await Configuration.create_async(
                name=config_data['ConfigurationName']
            )
        except Exception as e:
            if os.path.exists(wg_conf_path):
                os.remove(wg_conf_path)
            return StandardResponse(
                status=False,
                message=f"Failed to initialize configuration: {str(e)}"
            )
        
        # Restore database if it exists
        if os.path.exists(backup_redis):
            try:
                async with aiofiles.open(backup_redis, 'r') as f:
                    content = await f.read()
                    for line in content.splitlines():
                        line = line.strip()
                        if line:
                            if not _is_safe_sql_statement(line):
                                logger.warning(f"Skipping potentially unsafe SQL statement: {line}")
                                continue
                            
                            line = line.replace(
                                f'"{config_data["Backup"].split("_")[0]}"',
                                f'"{config_data["ConfigurationName"]}"'
                            )
                            await sqlUpdate(line)
            except Exception as e:
                await Configurations[config_data['ConfigurationName']].deleteConfiguration()
                Configurations.pop(config_data['ConfigurationName'])
                return StandardResponse(
                    status=False,
                    message=f"Failed to restore database: {str(e)}"
                )
        
        # Restore iptables scripts if they exist
        if os.path.exists(backup_iptables):
            try:
                async with aiofiles.open(backup_iptables, 'r') as f:
                    content = await f.read()
                    scripts = json.loads(content)
                
                script_mapping = {
                    'preup_script': ('PreUp', '-preup.sh'),
                    'postup_script': ('PostUp', '-postup.sh'),
                    'predown_script': ('PreDown', '-predown.sh'),
                    'postdown_script': ('PostDown', '-postdown.sh')
                }
                
                for script_key, (config_attr, suffix) in script_mapping.items():
                    if script_key in scripts:
                        script_path = os.path.join(iptables_dir, f"{config_data['ConfigurationName']}{suffix}")
                        async with aiofiles.open(script_path, 'w') as f:
                            await f.write(scripts[script_key])
                        os.chmod(script_path, 0o755)
                        
                        setattr(
                            Configurations[config_data['ConfigurationName']],
                            config_attr,
                            script_path
                        )
            except Exception as e:
                await Configurations[config_data['ConfigurationName']].deleteConfiguration()
                Configurations.pop(config_data['ConfigurationName'])
                return StandardResponse(
                    status=False,
                    message=f"Failed to restore iptables scripts: {str(e)}"
                )
    else:
        # Handle new configuration creation
        script_paths = {}  # Initialize before try block to ensure cleanup can access it
        config_script_dir = None  # Initialize before try block to ensure cleanup can access it
        try:
            config_name = config_data['ConfigurationName']
            
            script_types = {
                'PreUp': 'preup',
                'PostUp': 'postup',
                'PreDown': 'predown',
                'PostDown': 'postdown'
            }
            
            config_script_dir = os.path.join(iptables_dir, config_name)
            os.makedirs(config_script_dir, exist_ok=True)
            
            for script_type, script_name in script_types.items():
                if script_type in config_data and config_data.get(script_type):
                    script_path = os.path.join(config_script_dir, f"{script_name}.sh")
                    script_content = "#!/bin/bash\n\n"
                    script_content += f"# IPTables {script_type} Rules for {config_name}\n"
                    script_content += config_data.get(script_type, '')
                    async with aiofiles.open(script_path, 'w') as f:
                        await f.write(script_content)
                    os.chmod(script_path, 0o755)
                    script_paths[script_type] = script_path
            
            for script_type, path in script_paths.items():
                config_data[script_type] = path
            
            logger.debug(f"[API] Calling create_async for configuration: {config_name}")
            logger.debug(f"[API] Protocol being passed to create_async: {config_data.get('Protocol', 'NOT PROVIDED')}")
            logger.debug(f"[API] PrivateKey in config_data before create_async: present={bool(config_data.get('PrivateKey'))}, length={len(config_data.get('PrivateKey', '')) if config_data.get('PrivateKey') else 0}")
            logger.debug(f"[API] Data being passed to create_async (excluding PrivateKey): {json.dumps({k: v for k, v in config_data.items() if k != 'PrivateKey'}, indent=2)}")
            
            Configurations[config_name] = await Configuration.create_async(
                name=config_name,
                data=config_data
            )
            
            logger.info(f"[API] Successfully created configuration: {config_name}")
            logger.debug(f"[API] Final Protocol value: {Configurations[config_name].Protocol}")
            
        except Exception as e:
            logger.error(f"[API] Error creating configuration {config_name}: {str(e)}", exc_info=True)
            logger.error(f"[API] Error type: {type(e).__name__}")
            logger.error(f"[API] Protocol value at error time: {config_data.get('Protocol', 'NOT PROVIDED')}")
            original_error = e  # Preserve the original exception
            # Cleanup any script files that were created before the error
            for script_path in script_paths.values():
                if os.path.exists(script_path):
                    try:
                        os.remove(script_path)
                    except OSError as cleanup_error:
                        logger.warning(f"Failed to remove script file {script_path}: {cleanup_error}")
                    except Exception as cleanup_error:
                        logger.warning(f"Unexpected error removing script file {script_path}: {cleanup_error}")
            
            # Cleanup the config directory if it exists and is empty
            if config_script_dir and os.path.exists(config_script_dir):
                try:
                    if not os.listdir(config_script_dir):
                        os.rmdir(config_script_dir)
                        logger.debug(f"Removed empty config directory: {config_script_dir}")
                except OSError as cleanup_error:
                    logger.warning(f"Failed to remove config directory {config_script_dir}: {cleanup_error}")
                except Exception as cleanup_error:
                    logger.warning(f"Unexpected error removing config directory {config_script_dir}: {cleanup_error}")
            
            return StandardResponse(
                status=False,
                message=f"Failed to create configuration: {str(original_error)}"
            )
    
    # Handle AmneziaWG symlink
    logger.debug(f"[API] Checking Protocol for symlink creation: {config_data.get('Protocol', 'NOT PROVIDED')}")
    if config_data.get("Protocol") == "awg":
        logger.debug(f"[API] Creating AmneziaWG symlink for configuration: {config_data['ConfigurationName']}")
        try:
            conf_file_path = os.path.join(wgd_config_path, f'{config_data["ConfigurationName"]}.conf')
            symlink_path = os.path.join("/etc/amnezia/amneziawg", f'{config_data["ConfigurationName"]}.conf')
            
            if not os.path.islink(symlink_path):
                os.symlink(conf_file_path, symlink_path)
                logger.debug(f"Created symbolic link: {symlink_path} -> {conf_file_path}")
        except Exception as e:
            logger.warning(f"Failed to create AmneziaWG symlink: {str(e)}")
    
    return StandardResponse(status=True)


@router.get('/toggleConfiguration/', response_model=StandardResponse)
@handle_errors("Toggle configuration failed")
async def toggle_configuration(
    configurationName: str = Query(..., description="Configuration name"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Toggle configuration on/off"""
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    toggleStatus, msg = Configurations[configurationName].toggleConfiguration()
    return StandardResponse(
        status=toggleStatus,
        message=msg,
        data=Configurations[configurationName].Status
    )


@router.post('/updateConfiguration', response_model=StandardResponse)
@handle_errors("Error updating configuration")
async def update_configuration(
    update_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update configuration settings"""
    if "Name" not in update_data:
        return StandardResponse(
            status=False,
            message="Please provide Name field"
        )
    
    name = update_data.get("Name")
    if name not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    status, msg = Configurations[name].updateConfigurationSettings(update_data)
    
    # Safely get JSON data
    try:
        json_data = Configurations[name].toJson()
    except Exception as e:
        logger.error(f"Failed to serialize configuration {name} to JSON: {e}", exc_info=True)
        # Return success but without data if toJson fails
        return StandardResponse(
            status=status,
            message=msg,
            data=None
        )
    
    return StandardResponse(
        status=status,
        message=msg,
        data=json_data
    )


@router.get('/getConfigurationRawFile', response_model=StandardResponse)
async def get_configuration_raw_file(
    configurationName: str = Query(..., description="Configuration name"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get raw configuration file content"""
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    return StandardResponse(
        status=True,
        data={
            "path": Configurations[configurationName].configPath,
            "content": Configurations[configurationName].getRawConfigurationFile()
        }
    )


@router.post('/updateConfigurationRawFile', response_model=StandardResponse)
async def update_configuration_raw_file(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update raw configuration file"""
    configurationName = update_data.get('configurationName')
    rawConfiguration = update_data.get('rawConfiguration')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if not rawConfiguration:
        return StandardResponse(
            status=False,
            message="Please provide content"
        )
    
    status, err = await Configurations[configurationName].updateRawConfigurationFile(rawConfiguration)
    
    return StandardResponse(status=status, message=err)


@router.post('/deleteConfiguration', response_model=StandardResponse)
async def delete_configuration(
    delete_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Delete a WireGuard configuration"""
    if "Name" not in delete_data or delete_data.get("Name") not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide the configuration name you want to delete"
        )
    
    config_name = delete_data.get("Name")
    
    # Delete iptables script files
    script_types = ['preup', 'postup', 'predown', 'postdown']
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    
    config_script_dir = os.path.join(iptables_dir, config_name)
    if os.path.exists(config_script_dir):
        for script_type in script_types:
            script_path = os.path.join(config_script_dir, f"{script_type}.sh")
            try:
                if os.path.exists(script_path):
                    os.remove(script_path)
                    logger.debug(f"Deleted iptables script: {script_path}")
            except Exception as e:
                logger.warning(f"Failed to delete iptables script {script_path}: {str(e)}")
        
        try:
            if not os.listdir(config_script_dir):
                os.rmdir(config_script_dir)
                logger.debug(f"Removed empty config directory: {config_script_dir}")
        except Exception as e:
            logger.warning(f"Failed to remove config directory {config_script_dir}: {str(e)}")
    else:
        # Fallback to old format
        for script_type in script_types:
            script_path = os.path.join(iptables_dir, f"{config_name}-{script_type}.sh")
            try:
                if os.path.exists(script_path):
                    os.remove(script_path)
            except Exception as e:
                logger.warning(f"Failed to delete iptables script {script_path}: {str(e)}")
    
    # Delete the configuration
    status = await Configurations[config_name].deleteConfiguration()
    
    if status:
        Configurations.pop(config_name)
    
    return StandardResponse(status=status)


@router.post('/renameConfiguration', response_model=StandardResponse)
async def rename_configuration(
    rename_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Rename a WireGuard configuration"""
    keys = ["Name", "NewConfigurationName"]
    for k in keys:
        if (k not in rename_data or not rename_data.get(k) or
            (k == "Name" and rename_data.get(k) not in Configurations.keys())):
            return StandardResponse(
                status=False,
                message="Please provide the configuration name you want to rename"
            )
    
    status, message = await Configurations[rename_data.get("Name")].renameConfigurationAsync(
        rename_data.get("NewConfigurationName")
    )
    if status:
        Configurations.pop(rename_data.get("Name"))
        # Create new configuration using async factory
        Configurations[rename_data.get("NewConfigurationName")] = await Configuration.create_async(
            name=rename_data.get("NewConfigurationName")
        )
    
    return StandardResponse(status=status, message=message)


@router.get('/getWireguardConfigurationInfo', response_model=StandardResponse)
async def get_wireguard_configuration_info(
    configurationName: str = Query(..., description="Configuration name"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get detailed information about a WireGuard configuration"""
    logger.debug(f"getWireguardConfigurationInfo called for: {configurationName}")
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide configuration name"
        )
    
    # Refresh peer jobs
    from ...modules.Jobs import AllPeerJobs
    logger.debug(f"Refreshing AllPeerJobs data...")
    await AllPeerJobs._ensure_initialized()  # Ensure initialized and refresh jobs
    logger.debug(f"AllPeerJobs now has {len(AllPeerJobs.Jobs)} total jobs")
    
    # Get configuration and peers
    config = Configurations[configurationName]
    peers = await config.getPeersList()
    restricted_peers = await config.getRestrictedPeersList()
    
    logger.debug(f"Found {len(peers)} peers for configuration {configurationName}")
    
    # Convert peers to JSON
    peers_json = []
    for i, peer in enumerate(peers):
        try:
            logger.debug(f"Processing peer {i+1}: {peer.id}")
            # Handle async getShareLink before toJson
            try:
                await peer.getShareLink()
            except Exception as e:
                logger.warning(f"Failed to get share link for peer {peer.id}: {e}")
            peer_json = peer.toJson()
            logger.debug(f"Peer {peer.id} jobs: {len(peer_json.get('jobs', []))}")
            peers_json.append(peer_json)
        except Exception as e:
            logger.error(f"Error processing peer {i+1} ({getattr(peer, 'id', 'unknown')}): {e}", exc_info=True)
            # Continue with other peers even if one fails
    
    restricted_peers_json = []
    for peer in restricted_peers:
        try:
            # Handle async getShareLink before toJson
            try:
                await peer.getShareLink()
            except Exception as e:
                logger.warning(f"Failed to get share link for restricted peer {peer.id}: {e}")
            restricted_peers_json.append(peer.toJson())
        except Exception as e:
            logger.error(f"Error processing restricted peer {getattr(peer, 'id', 'unknown')}: {e}", exc_info=True)
    
    logger.debug(f"Returning {len(peers_json)} peers with jobs data")
    
    return StandardResponse(
        status=True,
        data={
            "configurationInfo": config.toJson(),
            "configurationPeers": peers_json,
            "configurationRestrictedPeers": restricted_peers_json
        }
    )


# ============================================================================
# System Status
# ============================================================================

@router.get('/systemStatus', response_model=StandardResponse)
async def get_system_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get system status (CPU, memory, disk, network, processes) with caching"""
    status_data = await _get_cached_system_status()
    
    if status_data is None:
        return StandardResponse(
            status=False,
            message="Failed to retrieve system status"
        )
    
    return StandardResponse(status=True, data=status_data)


# ============================================================================
# Server-Sent Events (SSE) for Config Status Stream
# ============================================================================

@router.get('/config-status-stream')
async def stream_config_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Stream configuration status updates via Server-Sent Events"""
    async def event_generator():
        while True:
            # Get all configuration statuses
            configs = {name: config.getStatus() for name, config in Configurations.items()}
            yield f"data: {json.dumps(configs)}\n\n"
            await asyncio.sleep(0.1)
    
    return StreamingResponse(
        event_generator(),
        media_type="text/event-stream"
    )
