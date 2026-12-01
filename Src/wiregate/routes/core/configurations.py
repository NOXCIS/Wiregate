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
    InitWireguardConfigurationsList,
    try_register_configuration,
    register_configuration,
    unregister_configuration,
    check_configuration_duplicates,
    update_configuration_indexes,
)
from ...modules.DataBase.Accessors import get_db
from ...modules.Config import wgd_config_path
from ...modules.Utilities import (
    GenerateWireguardPrivateKey,
    get_backup_paths, RegexMatch,
    ValidateIPAddressesWithRange,
)
from ...modules.Security.RouteDependencies import require_authentication
from ...modules.Security.Validation import resolve_under, validate_filename

from ._helpers import _is_safe_sql_statement, _get_cached_system_status, _get_cached_config_status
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
    # Configurations are loaded at startup; rescan only via explicit maintenance endpoints.
    import psutil

    def _iface_snapshot():
        addrs = psutil.net_if_addrs()
        return set(addrs.keys())

    iface_names = await asyncio.to_thread(_iface_snapshot)

    async def process_config(config):
        return await config.toJson(
            list_iface_names=iface_names,
            skip_live_address=True,
        )

    configs = await asyncio.gather(
        *[process_config(wc) for wc in list(Configurations.values())],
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
    refreshed_count = await asyncio.to_thread(refresh_all_public_keys)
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
    await InitWireguardConfigurationsList()
    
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

    if not ValidateIPAddressesWithRange(str(config_data.get("Address", ""))):
        return StandardResponse(
            status=False,
            message="Invalid Address: must be valid IPv4/IPv6 CIDR notation",
            data="Address",
        )
    
    # Generate private key if not provided or empty
    private_key_value = config_data.get("PrivateKey", "")
    logger.debug(f"[API] Checking PrivateKey - empty: {not private_key_value or (isinstance(private_key_value, str) and private_key_value.strip() == '')}")
    if not private_key_value or (isinstance(private_key_value, str) and private_key_value.strip() == ""):
        logger.debug("[API] PrivateKey not provided or empty, generating new key")
        try:
            private_success, generated_private_key = await asyncio.to_thread(
                GenerateWireguardPrivateKey
            )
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
    
    # Check duplicates (O(1) indexed lookups)
    is_duplicate, duplicate_message, duplicate_field = check_configuration_duplicates(
        config_data['ConfigurationName'],
        config_data['ListenPort'],
        config_data['Address'],
    )
    if is_duplicate:
        return StandardResponse(
            status=False,
            message=duplicate_message,
            data=duplicate_field,
        )
    
    # Create iptables directory
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    if not os.path.exists(iptables_dir):
        try:
            await asyncio.to_thread(os.makedirs, iptables_dir)
        except Exception as e:
            return StandardResponse(
                status=False,
                message=f"Failed to create iptables directory: {str(e)}"
            )
    
    wg_conf_base = DashboardConfig.GetConfig("Server", "wg_conf_path")[1]
    backup_mode = "Backup" in config_data
    
    if backup_mode:
        # Existing backup mode handling
        backup_filename = config_data["Backup"]
        
        is_valid, error_msg = validate_filename(backup_filename)
        if not is_valid:
            return StandardResponse(
                status=False,
                message=f"Invalid backup filename: {error_msg}"
            )
        
        if '..' in backup_filename or os.path.isabs(backup_filename):
            return StandardResponse(
                status=False,
                message="Invalid backup filename: path traversal detected"
            )
        
        config_name = backup_filename.split("_")[0]
        try:
            backup_paths = get_backup_paths(config_name)
            backup_file = resolve_under(backup_paths['config_dir'], backup_filename)
            backup_redis = resolve_under(
                backup_paths['config_dir'],
                backup_filename.replace('.conf', '.redis'),
            )
            backup_iptables = resolve_under(
                backup_paths['config_dir'],
                backup_filename.replace('.conf', '_iptables.json'),
            )
        except ValueError as e:
            return StandardResponse(status=False, message=str(e))
        
        if not os.path.exists(backup_file):
            return StandardResponse(
                status=False,
                message="Backup configuration file does not exist"
            )
        
        # Copy configuration file
        try:
            conf_ok, conf_err = validate_filename(
                f'{config_data["ConfigurationName"]}.conf'
            )
            if not conf_ok:
                return StandardResponse(
                    status=False,
                    message=f"Invalid configuration name: {conf_err}",
                )
            wg_conf_path = resolve_under(
                wg_conf_base,
                f'{config_data["ConfigurationName"]}.conf',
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
            created_config = await Configuration.create_async(
                name=config_data['ConfigurationName']
            )
            registered, register_message, register_field = try_register_configuration(
                config_data['ConfigurationName'],
                config_data['ListenPort'],
                config_data['Address'],
                created_config,
            )
            if not registered:
                await created_config.deleteConfiguration()
                return StandardResponse(
                    status=False,
                    message=register_message,
                    data=register_field,
                )
        except ValueError as e:
            return StandardResponse(status=False, message=str(e))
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
                manager = await get_db()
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
                            await manager.execute_query(line)
            except Exception as e:
                await Configurations[config_data['ConfigurationName']].deleteConfiguration()
                unregister_configuration(config_data['ConfigurationName'])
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
                        script_path = resolve_under(
                            iptables_dir,
                            f"{config_data['ConfigurationName']}{suffix}",
                        )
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
                unregister_configuration(config_data['ConfigurationName'])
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
            
            try:
                config_script_dir = resolve_under(iptables_dir, config_name)
            except ValueError as e:
                return StandardResponse(status=False, message=str(e))
            await asyncio.to_thread(os.makedirs, config_script_dir, exist_ok=True)
            
            for script_type, script_name in script_types.items():
                if script_type in config_data and config_data.get(script_type):
                    script_path = resolve_under(config_script_dir, f"{script_name}.sh")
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
            
            created_config = await Configuration.create_async(
                name=config_name,
                data=config_data
            )
            registered, register_message, register_field = try_register_configuration(
                config_name,
                config_data['ListenPort'],
                config_data['Address'],
                created_config,
            )
            if not registered:
                await created_config.deleteConfiguration()
                return StandardResponse(
                    status=False,
                    message=register_message,
                    data=register_field,
                )
            
            logger.info(f"[API] Successfully created configuration: {config_name}")
            logger.debug(f"[API] Final Protocol value: {Configurations[config_name].Protocol}")
            from ...modules.CORE.WorkerCoordination import notify_configuration_changed
            await notify_configuration_changed(config_name)
            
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
            conf_file_path = resolve_under(
                wgd_config_path,
                f'{config_data["ConfigurationName"]}.conf',
            )
            symlink_path = resolve_under(
                "/etc/amnezia/amneziawg",
                f'{config_data["ConfigurationName"]}.conf',
            )
            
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
    
    config = Configurations[name]
    old_port = str(config.ListenPort)
    old_address = config.Address
    status, msg = config.updateConfigurationSettings(update_data)
    if status and ("ListenPort" in update_data or "Address" in update_data):
        update_configuration_indexes(
            name,
            old_port,
            old_address,
            name,
            str(config.ListenPort),
            config.Address,
        )
    
    # Safely get JSON data
    try:
        json_data = await Configurations[name].toJson()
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
    
    try:
        config_script_dir = resolve_under(iptables_dir, config_name)
    except ValueError as e:
        return StandardResponse(status=False, message=str(e))
    if os.path.exists(config_script_dir):
        for script_type in script_types:
            script_path = resolve_under(config_script_dir, f"{script_type}.sh")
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
            try:
                script_path = resolve_under(iptables_dir, f"{config_name}-{script_type}.sh")
            except ValueError as e:
                return StandardResponse(status=False, message=str(e))
            try:
                if os.path.exists(script_path):
                    os.remove(script_path)
            except Exception as e:
                logger.warning(f"Failed to delete iptables script {script_path}: {str(e)}")
    
    # Delete the configuration
    status = await Configurations[config_name].deleteConfiguration()
    
    if status:
        unregister_configuration(config_name)
        from ...modules.CORE.WorkerCoordination import notify_configuration_changed
        await notify_configuration_changed(config_name)
    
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
    
    old_name = rename_data.get("Name")
    new_name = rename_data.get("NewConfigurationName")
    status, message = await Configurations[old_name].renameConfigurationAsync(new_name)
    if status:
        unregister_configuration(old_name)
        renamed_config = await Configuration.create_async(name=new_name)
        register_configuration(new_name, renamed_config)
    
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
    
    # Ensure peer jobs are loaded once (no full-table reload on every info request)
    from ...modules.Jobs import AllPeerJobs
    await AllPeerJobs._ensure_initialized()
    logger.debug(f"AllPeerJobs has {len(AllPeerJobs.Jobs)} total jobs")
    
    # Get configuration and peers — refresh WireGuard stats via TTL cache
    # so rapid UI refreshes don't hammer 'wg show' on every request.
    from ...dashboard import get_peer_data_cache
    config = Configurations[configurationName]
    await get_peer_data_cache().refresh_if_stale(config)
    peers = await config.getPeersList()
    restricted_peers = await config.getRestrictedPeersList()
    
    logger.debug(f"Found {len(peers)} peers for configuration {configurationName}")
    
    async def _peer_to_json(peer):
        try:
            await peer.getShareLink()
        except Exception as e:
            logger.warning(f"Failed to get share link for peer {peer.id}: {e}")
        return await peer.toJson()

    # Convert peers to JSON in parallel
    peer_json_results = await asyncio.gather(
        *[_peer_to_json(peer) for peer in peers],
        return_exceptions=True,
    )
    peers_json = []
    for i, result in enumerate(peer_json_results):
        if isinstance(result, Exception):
            peer_id = getattr(peers[i], 'id', 'unknown')
            logger.error(f"Error processing peer {i+1} ({peer_id}): {result}", exc_info=True)
            continue
        logger.debug(f"Peer {peers[i].id} jobs: {len(result.get('jobs', []))}")
        peers_json.append(result)

    restricted_json_results = await asyncio.gather(
        *[_peer_to_json(peer) for peer in restricted_peers],
        return_exceptions=True,
    )
    restricted_peers_json = []
    for i, result in enumerate(restricted_json_results):
        if isinstance(result, Exception):
            peer_id = getattr(restricted_peers[i], 'id', 'unknown')
            logger.error(f"Error processing restricted peer {peer_id}: {result}", exc_info=True)
            continue
        restricted_peers_json.append(result)
    
    logger.debug(f"Returning {len(peers_json)} peers with jobs data")
    
    return StandardResponse(
        status=True,
        data={
            "configurationInfo": await config.toJson(),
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
            configs = await _get_cached_config_status()
            yield f"data: {json.dumps(configs)}\n\n"
            await asyncio.sleep(1.5)
    
    return StreamingResponse(
        event_generator(),
        media_type="text/event-stream"
    )
