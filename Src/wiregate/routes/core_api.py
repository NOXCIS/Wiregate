"""
FastAPI Main API Router
Migrated from api.py Flask blueprint
Handles core CRUD operations for configurations, peers, and system status
"""
import os
#import pyotp
import psutil
import logging
import json
#import shutil
#import subprocess
from datetime import datetime
import time
from typing import Dict, Any, List, Optional
from fastapi import APIRouter, Query, Depends, WebSocket, WebSocketDisconnect, Cookie
from fastapi.responses import StreamingResponse
import asyncio
import aiofiles

from ..models.responses import StandardResponse
from ..models.requests import (
    PeerBulkAction,
    DashboardConfigUpdate
)
from ..modules.Core import (
    DashboardConfig, Configuration, Configurations,
    InitWireguardConfigurationsList
)
from ..modules.DataBase import sqlUpdate
from ..modules.Config import wgd_config_path
from ..modules.Utilities import (
    GenerateWireguardPublicKey, GenerateWireguardPrivateKey,
    get_backup_paths, RegexMatch
)
from ..modules.Share.ShareLink import AllPeerShareLinks
from ..modules.Security import (
    execute_awg_command
)
from ..modules.Security.fastapi_dependencies import require_authentication, get_async_db
from ..modules.Utilities import convert_response_object_to_dict
from ..modules.Async import (
    thread_pool, bulk_peer_status_check, redis_bulk_operations,
    file_operations, wg_command_operations, process_pool,
    bulk_peer_processing, bulk_peer_validation,
    bulk_peer_encryption, bulk_usage_analysis, bulk_qr_generation
)

logger = logging.getLogger('wiregate')

# Create router
router = APIRouter()


def _is_safe_sql_statement(sql: str) -> bool:
    """
    Validate that SQL statement is safe for execution
    WARNING: This is a basic check. Always prefer parameterized queries.
    This function should only be used for trusted, validated SQL statements.
    """
    if not sql or not isinstance(sql, str):
        return False
    
    sql_upper = sql.upper().strip()
    
    # Only allow specific operations that are safe when properly parameterized
    allowed_operations = ['INSERT', 'UPDATE', 'DELETE']
    if not any(sql_upper.startswith(op) for op in allowed_operations):
        return False
    
    # Block dangerous SQL patterns that could lead to injection
    dangerous_patterns = [
        'DROP TABLE', 'DROP DATABASE', 'DROP SCHEMA', 'DROP INDEX',
        'TRUNCATE', 'ALTER TABLE', 'ALTER DATABASE',
        'EXEC', 'EXECUTE', 'EXECUTE IMMEDIATE', 'SP_EXECUTESQL',
        'UNION', 'UNION ALL', 'UNION SELECT',
        '--', '/*', '*/', ';',  # SQL comment and statement separators
        'INFORMATION_SCHEMA', 'SYS.', 'MYSQL.', 'PG_', 'SYSTEM.',
        'XP_', 'SP_', 'OPENQUERY', 'OPENROWSET',
        'LOAD_FILE', 'INTO OUTFILE', 'INTO DUMPFILE',
        'SCRIPT', 'EVAL', 'SELECT INTO'
    ]
    
    for pattern in dangerous_patterns:
        if pattern in sql_upper:
            return False
    
    # Additional check: ensure no multiple statements (prevent stacked queries)
    if sql.count(';') > 1 or ';' in sql_upper.split('\n')[0]:
        # Allow one semicolon at the end, but not multiple statements
        if sql_upper.count(';') > 1 or (sql_upper.count(';') == 1 and not sql_upper.rstrip().endswith(';')):
            return False
    
    return True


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
async def refresh_public_keys(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Force refresh public keys for all configurations"""
    try:
        from ..modules.Core import refresh_all_public_keys
        refreshed_count = refresh_all_public_keys()
        return StandardResponse(
            status=True, 
            message=f"Refreshed public keys for {refreshed_count} configurations",
            data={"refreshed_count": refreshed_count}
        )
    except Exception as e:
        logger.error(f"Error refreshing public keys: {e}")
        return StandardResponse(
            status=False,
            message=f"Failed to refresh public keys: {str(e)}"
        )


@router.post('/cleanupOrphanedConfigurations', response_model=StandardResponse)
async def cleanup_orphaned_configurations(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Manually trigger cleanup of orphaned database configurations"""
    try:
        from ..modules.Core import cleanup_orphaned_configurations
        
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
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Error during cleanup: {str(e)}"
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
        from ..modules.Security import security_manager
        is_valid, error_msg = security_manager.validate_filename(backup_filename)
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
async def update_configuration(
    update_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update configuration settings"""
    try:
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
    except Exception as e:
        logger.error(f"Error updating configuration: {e}", exc_info=True)
        return StandardResponse(
            status=False,
            message=f"Failed to update configuration: {str(e)}"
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
    from ..modules.Jobs import AllPeerJobs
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
# Peer Management Endpoints
# ============================================================================

@router.post('/addPeers/{configName}', response_model=StandardResponse)
async def add_peers(
    configName: str,
    peer_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication),
    async_db = Depends(get_async_db)
):
    """Add peers to a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    try:
        bulkAdd: bool = peer_data.get("bulkAdd", False)
        bulkAddAmount: int = peer_data.get('bulkAddAmount', 0)
        preshared_key_bulkAdd: bool = peer_data.get('preshared_key_bulkAdd', False)
        
        public_key: str = peer_data.get('public_key', "")
        allowed_ips: list = peer_data.get('allowed_ips', "")
        
        endpoint_allowed_ip: str = peer_data.get(
            'endpoint_allowed_ip',
            DashboardConfig.GetConfig("Peers", "peer_endpoint_allowed_ip")[1]
        )
        dns_addresses: str = peer_data.get(
            'DNS',
            DashboardConfig.GetConfig("Peers", "peer_global_DNS")[1]
        )
        mtu: int = peer_data.get('mtu', int(DashboardConfig.GetConfig("Peers", "peer_MTU")[1]))
        keep_alive: int = peer_data.get('keepalive', int(DashboardConfig.GetConfig("Peers", "peer_keep_alive")[1]))
        preshared_key: str = peer_data.get('preshared_key', "")
        
        if type(mtu) is not int or mtu < 0 or mtu > 1460:
            mtu = int(DashboardConfig.GetConfig("Peers", "peer_MTU")[1])
        if type(keep_alive) is not int or keep_alive < 0:
            keep_alive = int(DashboardConfig.GetConfig("Peers", "peer_keep_alive")[1])
        if len(dns_addresses) == 0:
            dns_addresses = DashboardConfig.GetConfig("Peers", "peer_global_DNS")[1]
        if len(endpoint_allowed_ip) == 0:
            endpoint_allowed_ip = DashboardConfig.GetConfig("Peers", "peer_endpoint_allowed_ip")[1]
        
        config = Configurations.get(configName)
        if not bulkAdd and (len(public_key) == 0 or len(allowed_ips) == 0):
            return StandardResponse(
                status=False,
                message="Please provide at least public_key and allowed_ips"
            )
        
        if not config.getStatus():
            config.toggleConfiguration()
        
        availableIps = await config.getAvailableIP()
        
        if bulkAdd:
            if type(preshared_key_bulkAdd) is not bool:
                preshared_key_bulkAdd = False
            
            if type(bulkAddAmount) is not int or bulkAddAmount < 1:
                return StandardResponse(
                    status=False,
                    message="Please specify amount of peers you want to add"
                )
            if not availableIps[0]:
                return StandardResponse(
                    status=False,
                    message="No more available IP can assign"
                )
            if bulkAddAmount > len(availableIps[1]):
                return StandardResponse(
                    status=False,
                    message=f"The maximum number of peers can add is {len(availableIps[1])}"
                )
            
            keyPairs = []
            for i in range(bulkAddAmount):
                # Generate private key
                private_success, newPrivateKey = GenerateWireguardPrivateKey()
                if not private_success or not newPrivateKey:
                    return StandardResponse(
                        status=False,
                        message=f"Failed to generate private key for peer {i+1}"
                    )
                
                # Generate public key from private key
                public_success, newPublicKey = GenerateWireguardPublicKey(newPrivateKey)
                if not public_success or not newPublicKey:
                    return StandardResponse(
                        status=False,
                        message=f"Failed to generate public key for peer {i+1}"
                    )
                
                # Generate preshared key if needed
                preshared_key = ""
                if preshared_key_bulkAdd:
                    psk_success, psk_key = GenerateWireguardPrivateKey()
                    if psk_success and psk_key:
                        preshared_key = psk_key
                
                keyPairs.append({
                    "private_key": newPrivateKey,
                    "id": newPublicKey,
                    "preshared_key": preshared_key,
                    "allowed_ip": availableIps[1][i],
                    "name": f"BulkPeer #{(i + 1)}_{datetime.now().strftime('%Y%m%d_%H%M%S')}",
                    "DNS": dns_addresses,
                    "endpoint_allowed_ip": endpoint_allowed_ip,
                    "mtu": mtu,
                    "keepalive": keep_alive,
                    "wgtcptunnel_enabled": peer_data.get('wgtcptunnel_enabled', False)
                })
            
            if len(keyPairs) == 0:
                return StandardResponse(
                    status=False,
                    message="Generating key pairs by bulk failed"
                )
            
            logger.debug(f"API: Calling addPeersAsync with {len(keyPairs)} bulk peers")
            result = await config.addPeersAsync(keyPairs)
            logger.debug(f"API: addPeersAsync result: {result}")
            return StandardResponse(status=True)
        else:
            if config.searchPeer(public_key)[0] is True:
                return StandardResponse(
                    status=False,
                    message=f"This peer already exist"
                )
            
            name = peer_data.get("name", "")
            private_key = peer_data.get("private_key", "")
            
            # Validate peer name uniqueness
            if name:
                existing_peers = await config.getPeersList()
                for existing_peer in existing_peers:
                    if existing_peer.name == name:
                        return StandardResponse(
                            status=False,
                            message=f"A peer with the name '{name}' already exists in this configuration"
                        )
            
            for i in allowed_ips:
                if i not in availableIps[1]:
                    return StandardResponse(
                        status=False,
                        message=f"This IP is not available: {i}"
                    )
            
            logger.debug(f"API: Calling addPeersAsync with single peer: {public_key[:8]}...")
            status = await config.addPeersAsync([{
                "name": name,
                "id": public_key,
                "private_key": private_key,
                "allowed_ip": ','.join(allowed_ips),
                "preshared_key": preshared_key,
                "endpoint_allowed_ip": endpoint_allowed_ip,
                "DNS": dns_addresses,
                "mtu": mtu,
                "keepalive": keep_alive,
                "wgtcptunnel_enabled": peer_data.get('wgtcptunnel_enabled', False)
            }])
            return StandardResponse(status=status)
    except Exception as e:
        logger.error(f"Add peers failed: {e}")
        return StandardResponse(
            status=False,
            message="Add peers failed. Please see data for specific issue"
        )


@router.post('/updatePeerSettings/{configName}', response_model=StandardResponse)
async def update_peer_settings(
    configName: str,
    peer_update: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update peer settings"""
    peer_id = peer_update.get('id')
    
    if not peer_id or configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    wireguardConfig = Configurations[configName]
    foundPeer, peer = wireguardConfig.searchPeer(peer_id)
    
    if foundPeer:
        # Use current values if not provided in update
        result = await peer.updatePeerAsync(
            peer_update.get('name') if peer_update.get('name') is not None else peer.name,
            peer_update.get('private_key') if peer_update.get('private_key') is not None else "",
            peer_update.get('preshared_key') if peer_update.get('preshared_key') is not None else "",
            peer_update.get('DNS') if peer_update.get('DNS') is not None else peer.DNS,
            peer_update.get('allowed_ip') if peer_update.get('allowed_ip') is not None else peer.allowed_ip,
            peer_update.get('endpoint_allowed_ip') if peer_update.get('endpoint_allowed_ip') is not None else peer.endpoint_allowed_ip,
            peer_update.get('mtu') if peer_update.get('mtu') is not None else peer.mtu,
            peer_update.get('keepalive') if peer_update.get('keepalive') is not None else peer.keepalive,
            peer_update.get('I1'),
            peer_update.get('I2'),
            peer_update.get('I3'),
            peer_update.get('I4'),
            peer_update.get('I5'),
            peer_update.get('wgtcptunnel_enabled') if 'wgtcptunnel_enabled' in peer_update else None
        )
        result_dict = convert_response_object_to_dict(result)
        return StandardResponse(**result_dict)
    
    return StandardResponse(status=False, message="Peer does not exist")


@router.post('/resetPeerData/{configName}', response_model=StandardResponse)
async def reset_peer_data(
    configName: str,
    reset_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Reset peer data usage"""
    peer_id = reset_data.get('id')
    reset_type = reset_data.get('type')
    
    if not peer_id or configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    wgc = Configurations.get(configName)
    foundPeer, peer = wgc.searchPeer(peer_id)
    
    if not foundPeer:
        return StandardResponse(
            status=False,
            message="Configuration/Peer does not exist"
        )
    
    # resetDataUsage calls async database method, need to await it
    # Default to "total" if type not provided
    if not reset_type:
        reset_type = "total"
    result = await wgc.db.reset_peer_data_usage(peer_id, reset_type)
    return StandardResponse(status=result)


@router.post('/deletePeers/{configName}', response_model=StandardResponse)
async def delete_peers(
    configName: str,
    delete_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Delete multiple peers from a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    if len(delete_data.peers) == 0:
        return StandardResponse(
            status=False,
            message="Please specify one or more peers"
        )
    
    configuration = Configurations.get(configName)
    result = await configuration.deletePeersAsync(delete_data.peers)
    result_dict = convert_response_object_to_dict(result)
    return StandardResponse(**result_dict)


@router.post('/restrictPeers/{configName}', response_model=StandardResponse)
async def restrict_peers(
    configName: str,
    restrict_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Restrict multiple peers"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    if len(restrict_data.peers) == 0:
        return StandardResponse(
            status=False,
            message="Please specify one or more peers"
        )
    
    configuration = Configurations.get(configName)
    result = await configuration.restrictPeersAsync(restrict_data.peers)
    result_dict = convert_response_object_to_dict(result)
    return StandardResponse(**result_dict)


@router.post('/allowAccessPeers/{configName}', response_model=StandardResponse)
async def allow_access_peers(
    configName: str,
    allow_data: PeerBulkAction,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Allow access to restricted peers"""
    try:
        if configName not in Configurations.keys():
            return StandardResponse(
                status=False,
                message="Configuration does not exist"
            )
        
        if len(allow_data.peers) == 0:
            return StandardResponse(
                status=False,
                message="Please specify one or more peers"
            )
        
        configuration = Configurations.get(configName)
        result = await configuration.allowAccessPeersAsync(allow_data.peers)
        result_dict = convert_response_object_to_dict(result)
        return StandardResponse(**result_dict)
        
    except Exception as e:
        logger.error(f"allowAccessPeers: {str(e)}")
        return StandardResponse(
            status=False,
            message=f"Internal server error: {str(e)}"
        )


@router.get("/downloadPeer/{configName}", response_model=StandardResponse)
async def download_peer(
    configName: str,
    id: str = Query(..., description="Peer ID"),
    tls_allow_self_signed: bool = Query(None, description="Allow self-signed certificates for TLS verification"),
    tls_skip_verification: bool = Query(None, description="Skip TLS certificate verification (insecure)"),
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Download peer configuration with optional TLS verification settings"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    configuration = Configurations[configName]
    peerFound, peer = configuration.searchPeer(id)
    
    if not id or not peerFound:
        return StandardResponse(
            status=False,
            message="Peer does not exist"
        )
    
    # Pass TLS verification options to downloadPeer
    return StandardResponse(
        status=True,
        data=peer.downloadPeer(
            tls_allow_self_signed=tls_allow_self_signed,
            tls_skip_verification=tls_skip_verification
        )
    )


@router.get("/downloadAllPeers/{configName}", response_model=StandardResponse)
async def download_all_peers(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Download all peers configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    configuration = Configurations[configName]
    peerData = []
    untitledPeer = 0
    
    for i in configuration.Peers:
        file = i.downloadPeer()
        if file["fileName"] == "UntitledPeer_" + configName:
            file["fileName"] = str(untitledPeer) + "_" + file["fileName"]
            untitledPeer += 1
        peerData.append(file)
    
    return StandardResponse(status=True, data=peerData)


@router.get("/getAvailableIPs/{configName}", response_model=StandardResponse)
async def get_available_ips(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get available IPs for a configuration"""
    if configName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Configuration does not exist"
        )
    
    status, ips = await Configurations.get(configName).getAvailableIP()
    return StandardResponse(status=status, data=ips)


# ============================================================================
# Share Link Management
# ============================================================================

@router.post('/sharePeer/create', response_model=StandardResponse)
async def share_peer_create(
    share_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Create a peer share link"""
    Configuration = share_data.get('Configuration')
    Peer = share_data.get('Peer')
    ExpireDate = share_data.get('ExpireDate')
    
    if Configuration is None or Peer is None:
        return StandardResponse(
            status=False,
            message="Please specify configuration and peers"
        )
    
    activeLink = await AllPeerShareLinks.getLink(Configuration, Peer)
    if len(activeLink) > 0:
        return StandardResponse(
            status=True,
            message="This peer is already sharing. Please view data for shared link.",
            data=activeLink[0].toJson()
        )
    
    status, message = await AllPeerShareLinks.addLink(Configuration, Peer, ExpireDate)
    if not status:
        return StandardResponse(status=status, message=message)
    
    links = await AllPeerShareLinks.getLinkByID(message)
    return StandardResponse(status=True, data=[link.toJson() for link in links])


@router.post('/sharePeer/update', response_model=StandardResponse)
async def share_peer_update(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update a peer share link"""
    ShareID: str = update_data.get("ShareID")
    ExpireDate: str = update_data.get("ExpireDate")
    
    if ShareID is None:
        return StandardResponse(
            status=False,
            message="Please specify ShareID"
        )
    
    if len(await AllPeerShareLinks.getLinkByID(ShareID)) == 0:
        return StandardResponse(
            status=False,
            message="ShareID does not exist"
        )
    
    status, message = await AllPeerShareLinks.updateLinkExpireDate(ShareID, ExpireDate)
    if not status:
        return StandardResponse(status=status, message=message)
    
    links = await AllPeerShareLinks.getLinkByID(ShareID)
    return StandardResponse(status=True, data=[link.toJson() for link in links])


@router.get('/sharePeer/get', response_model=StandardResponse)
async def share_peer_get(
    ShareID: str = Query(..., description="Share ID")
):
    """Get shared peer configuration (public endpoint)"""
    if not ShareID:
        return StandardResponse(
            status=False,
            message="Please provide ShareID"
        )
    
    link = AllPeerShareLinks.getLinkByID(ShareID)
    if len(link) == 0:
        return StandardResponse(
            status=False,
            message="This link is either expired or invalid"
        )
    
    l = link[0]
    if l.Configuration not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="The peer you're looking for does not exist"
        )
    
    c = Configurations.get(l.Configuration)
    fp, p = c.searchPeer(l.Peer)
    
    if not fp:
        return StandardResponse(
            status=False,
            message="The peer you're looking for does not exist"
        )
    
    return StandardResponse(status=True, data=p.downloadPeer())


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
        try:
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
        except Exception as e:
            logger.error(f"[newDashboardAPIKey] Error creating API key: {e}", exc_info=True)
            return StandardResponse(status=False, message=str(e))
    
    logger.warning("[newDashboardAPIKey] API Keys function is disabled")
    return StandardResponse(
        status=False,
        message="Dashboard API Keys function is disabled"
    )


@router.post('/deleteDashboardAPIKey', response_model=StandardResponse)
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
        try:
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
        except Exception as e:
            logger.error(f"[deleteDashboardAPIKey] Error deleting API key: {e}", exc_info=True)
            return StandardResponse(status=False, message=str(e))
    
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


# ============================================================================
# IPTables Script Management
# ============================================================================

# Map config hook key to script filename (for create-when-empty)
_SCRIPT_TYPE_TO_FILENAME = {
    'PreUp': 'preup.sh',
    'PostUp': 'postup.sh',
    'PreDown': 'predown.sh',
    'PostDown': 'postdown.sh',
}


async def _create_and_persist_hook_script(
    config: Configuration,
    script_type: str,
    script_content: str,
) -> tuple[bool, str, Optional[str]]:
    """Create a new hook script file when none exists, set config attribute, and persist to .conf.
    Returns (success, message, path_or_none)."""
    script_filename = _SCRIPT_TYPE_TO_FILENAME.get(script_type)
    if not script_filename:
        return False, f"Unknown script type: {script_type}", None
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    config_script_dir = os.path.join(iptables_dir, config.Name)
    try:
        os.makedirs(config_script_dir, exist_ok=True)
    except OSError as e:
        return False, f"Failed to create script directory: {str(e)}", None
    script_path = os.path.join(config_script_dir, script_filename)
    try:
        async with aiofiles.open(script_path, 'w') as f:
            content = script_content if script_content.strip() else "#!/bin/bash\n\n"
            await f.write(content)
        os.chmod(script_path, 0o755)
    except (OSError, IOError) as e:
        return False, f"Failed to write script file: {str(e)}", None
    setattr(config, script_type, script_path)
    success, msg = await asyncio.to_thread(
        config.updateConfigurationSettings,
        {script_type: script_path},
    )
    if not success:
        return False, msg or "Failed to persist configuration", None
    return True, "", script_path


@router.post('/getConfigTablesPreUp', response_model=StandardResponse)
async def get_config_tables_preup(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PreUp iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPreUp()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PreUp scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_preup": Configurations[configurationName].PreUp
        }
    )


@router.post('/getConfigTablesPostUp', response_model=StandardResponse)
async def get_config_tables_postup(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PostUp iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPostUp()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PostUp scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_postup": Configurations[configurationName].PostUp
        }
    )


@router.post('/getConfigTablesPostDown', response_model=StandardResponse)
async def get_config_tables_postdown(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PostDown iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPostDown()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PostDown scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_postdown": Configurations[configurationName].PostDown
        }
    )


@router.post('/getConfigTablesPreDown', response_model=StandardResponse)
async def get_config_tables_predown(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PreDown iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPreDown()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PreDown scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_predown": Configurations[configurationName].PreDown
        }
    )


@router.post('/updateConfigTablesPreUp', response_model=StandardResponse)
async def update_config_tables_preup(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PreUp iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPreUp()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PreUp', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PreUp script created successfully",
            data={"path": path} if path else None,
        )

    try:
        for path in script_paths:
            async with aiofiles.open(path, 'w') as f:
                await f.write(script_content)
            os.chmod(path, 0o755)
        return StandardResponse(
            status=True,
            message="PreUp script updated successfully"
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update script: {str(e)}"
        )


@router.post('/updateConfigTablesPostUp', response_model=StandardResponse)
async def update_config_tables_postup(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PostUp iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPostUp()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PostUp', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PostUp script created successfully",
            data={"path": path} if path else None,
        )

    try:
        for path in script_paths:
            async with aiofiles.open(path, 'w') as f:
                await f.write(script_content)
            os.chmod(path, 0o755)
        return StandardResponse(
            status=True,
            message="PostUp script updated successfully"
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update script: {str(e)}"
        )


@router.post('/updateConfigTablesPreDown', response_model=StandardResponse)
async def update_config_tables_predown(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PreDown iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPreDown()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PreDown', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PreDown script created successfully",
            data={"path": path} if path else None,
        )

    try:
        for path in script_paths:
            async with aiofiles.open(path, 'w') as f:
                await f.write(script_content)
            os.chmod(path, 0o755)
        return StandardResponse(
            status=True,
            message="PreDown script updated successfully"
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update script: {str(e)}"
        )


@router.post('/updateConfigTablesPostDown', response_model=StandardResponse)
async def update_config_tables_postdown(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PostDown iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPostDown()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PostDown', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PostDown script created successfully",
            data={"path": path} if path else None,
        )

    try:
        for path in script_paths:
            async with aiofiles.open(path, 'w') as f:
                await f.write(script_content)
            os.chmod(path, 0o755)
        return StandardResponse(
            status=True,
            message="PostDown script updated successfully"
        )
    except Exception as e:
        return StandardResponse(
            status=False,
            message=f"Failed to update script: {str(e)}"
        )


# ============================================================================
# System Status
# ============================================================================

# Simple in-memory cache for system status
_system_status_cache = {}
_cache_ttl = 2  # 2 seconds TTL

async def _get_cached_system_status():
    """Get system status with caching"""
    current_time = time.time()
    
    # Check if cache is valid
    if 'data' in _system_status_cache and 'timestamp' in _system_status_cache:
        if current_time - _system_status_cache['timestamp'] < _cache_ttl:
            return _system_status_cache['data']
    
    # Cache is invalid or doesn't exist, fetch fresh data
    try:
        # CPU Information - run in thread pool to avoid blocking
        try:
            cpu_percpu = await asyncio.to_thread(psutil.cpu_percent, interval=0.1, percpu=True)
            cpu = await asyncio.to_thread(psutil.cpu_percent, interval=0.1)
        except Exception as e:
            cpu_percpu = []
            cpu = None
            logger.warning(f"Could not retrieve CPU information: {e}")
        
        # Memory Information - run in thread pool
        try:
            memory = await asyncio.to_thread(psutil.virtual_memory)
            try:
                swap_memory = await asyncio.to_thread(psutil.swap_memory)
            except AttributeError:
                swap_memory = None
        except Exception as e:
            memory = None
            swap_memory = None
            logger.warning(f"Could not retrieve memory information: {e}")
        
        # Disk Information - run in thread pool
        try:
            disks = await asyncio.to_thread(psutil.disk_partitions, all=False)
            disk_status = {}
            for d in disks:
                if d.fstype in ('squashfs', 'devfs', 'fdescfs', 'devtmpfs'):
                    continue
                try:
                    detail = await asyncio.to_thread(psutil.disk_usage, d.mountpoint)
                    disk_status[d.mountpoint] = {
                        "total": detail.total,
                        "used": detail.used,
                        "free": detail.free,
                        "percent": detail.percent
                    }
                except (OSError, PermissionError) as disk_e:
                    logger.warning(f"Could not retrieve disk information for {d.mountpoint}: {disk_e}")
        except Exception as e:
            disk_status = {}
            logger.warning(f"Could not retrieve disk partitions: {e}")
        
        # Network Information
        try:
            is_awg_kernel_loaded = False
            try:
                # Use async subprocess
                process = await asyncio.create_subprocess_exec(
                    'lsmod', stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
                )
                stdout, stderr = await process.communicate()
                is_awg_kernel_loaded = 'amneziawg' in stdout.decode()
            except Exception:
                try:
                    async with aiofiles.open('/proc/modules', 'r') as f:
                        content = await f.read()
                        is_awg_kernel_loaded = 'amneziawg' in content
                except Exception:
                    pass
            
            network = await asyncio.to_thread(psutil.net_io_counters, pernic=True, nowrap=True)
            network_status = {}
            
            for interface, stats in network.items():
                if interface in ('lo', 'lo0'):
                    continue
                network_status[interface] = {
                    "byte_sent": stats.bytes_sent,
                    "byte_recv": stats.bytes_recv
                }
            
            # Handle amneziawg interfaces
            if is_awg_kernel_loaded:
                for name, config in Configurations.items():
                    if config.get_iface_proto() == "awg" and config.getStatus():
                        if name in network_status:
                            logger.info(f"Enhancing network stats for amneziawg interface: {name}")
                            try:
                                result = execute_awg_command('show', name, subcommand='transfer')
                                if result['success']:
                                    data_usage = result['stdout'].split("\n")
                                    total_recv = 0
                                    total_sent = 0
                                    
                                    for line in data_usage:
                                        if line.strip():
                                            parts = line.split('\t')
                                            if len(parts) >= 3:
                                                total_sent += int(parts[1])
                                                total_recv += int(parts[2])
                                    
                                    network_status[name]["byte_sent"] = max(
                                        network_status[name]["byte_sent"], total_sent
                                    )
                                    network_status[name]["byte_recv"] = max(
                                        network_status[name]["byte_recv"], total_recv
                                    )
                            except Exception as e:
                                logger.warning(f"Failed to get enhanced stats for {name}: {e}")
        except Exception as e:
            network_status = {}
            logger.warning(f"Could not retrieve network information: {e}")
        
        # Process Information - run in thread pool to avoid blocking
        try:
            def get_process_info():
                processes = []
                for proc in psutil.process_iter():
                    try:
                        with proc.oneshot():
                            name = proc.name()
                            try:
                                cmdline = ' '.join(proc.cmdline())
                            except (psutil.NoSuchProcess, psutil.AccessDenied):
                                cmdline = name
                            
                            cpu_percent = proc.cpu_percent(interval=None)
                            mem_percent = proc.memory_percent()
                            
                            processes.append({
                                "name": name,
                                "command": cmdline,
                                "pid": proc.pid,
                                "cpu_percent": cpu_percent,
                                "memory_percent": mem_percent
                            })
                    except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                        continue
                    except Exception as proc_e:
                        logger.warning(f"Error getting process info: {proc_e}")
                        continue
                return processes
            
            processes = await asyncio.to_thread(get_process_info)
            
            cpu_top_10 = sorted(
                [p for p in processes if p['cpu_percent'] is not None],
                key=lambda x: x['cpu_percent'],
                reverse=True
            )[:10]
            
            memory_top_10 = sorted(
                [p for p in processes if p['memory_percent'] is not None],
                key=lambda x: x['memory_percent'],
                reverse=True
            )[:10]
        except Exception as e:
            cpu_top_10 = []
            memory_top_10 = []
            logger.warning(f"Could not retrieve process information: {e}")
        
        # Construct status dictionary
        status_data = {
            "cpu": {
                "cpu_percent": cpu,
                "cpu_percent_per_cpu": cpu_percpu,
            },
            "memory": {
                "virtual_memory": {
                    "total": getattr(memory, 'total', None),
                    "available": getattr(memory, 'available', None),
                    "percent": getattr(memory, 'percent', None)
                },
                "swap_memory": {
                    "total": getattr(swap_memory, 'total', None) if swap_memory else None,
                    "used": getattr(swap_memory, 'used', None) if swap_memory else None,
                    "percent": getattr(swap_memory, 'percent', None) if swap_memory else None
                } if swap_memory else None
            },
            "disk": disk_status,
            "network": network_status,
            "process": {
                "cpu_top_10": cpu_top_10,
                "memory_top_10": memory_top_10
            }
        }
        
        # Cache the result
        _system_status_cache['data'] = status_data
        _system_status_cache['timestamp'] = current_time
        
        return status_data
        
    except Exception as e:
        logger.error(f"Error retrieving system status: {e}")
        return None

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


# ============================================================================
# Thread Pool API Endpoints
# ============================================================================

@router.get('/threadPool/status', response_model=StandardResponse)
async def thread_pool_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get thread pool status and statistics"""
    try:
        status = {
            'active': thread_pool.executor is not None,
            'max_workers': thread_pool.max_workers,
            'thread_count': len(thread_pool.executor._threads) if thread_pool.executor else 0
        }
        return StandardResponse(status=True, data=status)
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/threadPool/bulkPeerStatus', response_model=StandardResponse)
async def bulk_peer_status(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Check status of multiple peers in parallel using thread pool"""
    try:
        peer_ids = bulk_data.get('peer_ids', [])
        config_name = bulk_data.get('config_name')
        
        if not peer_ids:
            return StandardResponse(status=False, message="No peer IDs provided")
        
        results = bulk_peer_status_check(peer_ids, config_name)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_checked': len(results),
                'successful': len([r for r in results if r.get('status') == 'connected'])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/threadPool/bulkRedisOps', response_model=StandardResponse)
async def bulk_redis_ops(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple Redis operations in parallel using thread pool"""
    try:
        operations = bulk_data.get('operations', [])
        
        if not operations:
            return StandardResponse(status=False, message="No operations provided")
        
        results = redis_bulk_operations(operations)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_operations': len(results),
                'successful': len([r for r in results if r is not None and 'error' not in str(r)])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/threadPool/bulkFileOps', response_model=StandardResponse)
async def bulk_file_ops(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple file operations in parallel using thread pool"""
    try:
        operations = bulk_data.get('operations', [])
        
        if not operations:
            return StandardResponse(status=False, message="No operations provided")
        
        results = file_operations(operations)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_operations': len(results),
                'successful': len([r for r in results if r is not None and 'error' not in str(r)])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/threadPool/bulkWgCommands', response_model=StandardResponse)
async def bulk_wg_commands(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple WireGuard commands in parallel using thread pool"""
    try:
        commands = bulk_data.get('commands', [])
        
        if not commands:
            return StandardResponse(status=False, message="No commands provided")
        
        results = wg_command_operations(commands)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_commands': len(results),
                'successful': len([r for r in results if r.get('success', False)])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


# ============================================================================
# Process Pool API Endpoints
# ============================================================================

@router.get('/processPool/status', response_model=StandardResponse)
async def process_pool_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get process pool status and statistics"""
    try:
        status = {
            'active': process_pool.pool is not None,
            'max_workers': process_pool.max_workers,
            'process_count': len(process_pool.pool._pool) if process_pool.pool else 0
        }
        return StandardResponse(status=True, data=status)
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/bulkPeerProcessing', response_model=StandardResponse)
async def bulk_peer_processing_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Process multiple peers in parallel using process pool"""
    try:
        peers_data = bulk_data.get('peers_data', [])
        
        if not peers_data:
            return StandardResponse(status=False, message="No peer data provided")
        
        results = bulk_peer_processing(peers_data)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_processed': len(results),
                'successful': len([r for r in results if r is not None])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/bulkPeerValidation', response_model=StandardResponse)
async def bulk_peer_validation_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Validate multiple peers in parallel using process pool"""
    try:
        peers_data = bulk_data.get('peers_data', [])
        
        if not peers_data:
            return StandardResponse(status=False, message="No peer data provided")
        
        results = bulk_peer_validation(peers_data)
        valid_count = len([r for r in results if r.get('valid', False)])
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_validated': len(results),
                'valid_count': valid_count,
                'invalid_count': len(results) - valid_count
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/bulkPeerEncryption', response_model=StandardResponse)
async def bulk_peer_encryption_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Encrypt multiple peers in parallel using process pool"""
    try:
        peers_data = bulk_data.get('peers_data', [])
        
        if not peers_data:
            return StandardResponse(status=False, message="No peer data provided")
        
        results = bulk_peer_encryption(peers_data)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_encrypted': len(results),
                'successful': len([r for r in results if r is not None])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/bulkUsageAnalysis', response_model=StandardResponse)
async def bulk_usage_analysis_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Analyze usage patterns for multiple peers in parallel using process pool"""
    try:
        usage_data_list = bulk_data.get('usage_data_list', [])
        
        if not usage_data_list:
            return StandardResponse(status=False, message="No usage data provided")
        
        results = bulk_usage_analysis(usage_data_list)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_analyzed': len(results),
                'successful': len([r for r in results if r is not None])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/bulkQrGeneration', response_model=StandardResponse)
async def bulk_qr_generation_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Generate QR codes for multiple peers in parallel using process pool"""
    try:
        peer_data_list = bulk_data.get('peer_data_list', [])
        
        if not peer_data_list:
            return StandardResponse(status=False, message="No peer data provided")
        
        results = bulk_qr_generation(peer_data_list)
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'total_generated': len(results),
                'successful': len([r for r in results if r is not None])
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


@router.post('/processPool/performanceTest', response_model=StandardResponse)
async def process_pool_performance_test(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Test process pool performance with CPU-intensive tasks"""
    try:
        task_count = bulk_data.get('task_count', 10)
        
        # Generate test data
        test_peers = []
        for i in range(task_count):
            test_peers.append({
                'id': f'test_peer_{i}',
                'name': f'Test Peer {i}',
                'public_key': 'A' * 44 + '=',
                'allowed_ips': f'10.0.0.{i}/32',
                'endpoint': f'example.com:{51820 + i}'
            })
        
        start_time = time.time()
        results = bulk_peer_processing(test_peers)
        end_time = time.time()
        duration = end_time - start_time
        
        return StandardResponse(
            status=True,
            data={
                'results': results,
                'task_count': task_count,
                'duration': duration,
                'tasks_per_second': task_count / duration if duration > 0 else 0,
                'avg_time_per_task': duration / task_count if task_count > 0 else 0
            }
        )
    except Exception as e:
        return StandardResponse(status=False, message=str(e))


# ============================================================================
# WgTcpTunnel API Endpoints
# ============================================================================

@router.post('/wgtcptunnel/enable/{configName}', response_model=StandardResponse)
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
    try:
        from ..modules.WgTcpTunnelManager import enable_wgtcptunnel as enable_tunnel
        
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
        
        result = enable_tunnel(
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
    
    except Exception as e:
        logger.error(f"Failed to enable wg-tcp-tunnel: {e}")
        return StandardResponse(status=False, message=str(e))


@router.post('/wgtcptunnel/disable/{configName}', response_model=StandardResponse)
async def disable_wgtcptunnel(
    configName: str,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Disable wg-tcp-tunnel for a WireGuard configuration"""
    try:
        from ..modules.WgTcpTunnelManager import disable_wgtcptunnel as disable_tunnel
        
        result = disable_tunnel(configName)
        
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
    
    except Exception as e:
        logger.error(f"Failed to disable wg-tcp-tunnel: {e}")
        return StandardResponse(status=False, message=str(e))


@router.get('/wgtcptunnel/status', response_model=StandardResponse)
async def get_wgtcptunnel_status(
    configName: Optional[str] = None,
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get the status of wg-tcp-tunnel server(s)"""
    try:
        from ..modules.WgTcpTunnelManager import get_wgtcptunnel_status as get_status
        
        status = get_status(configName)
        
        return StandardResponse(
            status=True,
            data=status
        )
    except Exception as e:
        logger.error(f"Failed to get wg-tcp-tunnel status: {e}")
        return StandardResponse(status=False, message=str(e))


@router.get('/wgtcptunnel/routes', response_model=StandardResponse)
async def get_wgtcptunnel_routes(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get all configured wg-tcp-tunnel routes"""
    try:
        from ..modules.WgTcpTunnelManager import get_wgtcptunnel_routes as get_routes
        
        routes = get_routes()
        
        return StandardResponse(
            status=True,
            data=routes
        )
    except Exception as e:
        logger.error(f"Failed to get wg-tcp-tunnel routes: {e}")
        return StandardResponse(status=False, message=str(e))


# ============================================================================
# WebSocket Real-Time Updates
# ============================================================================

class SecureWebSocketManager:
    """
    Secure WebSocket connection manager with authentication and rate limiting.
    Replaces polling with real-time push updates.
    """
    
    def __init__(self):
        self.active_connections: Dict[str, Dict[WebSocket, Dict]] = {
            'configurations': {},
            'peer_list': {},
            'system_status': {},
            'traffic_data': {},
            'tor_logs': {},
            'tls_pipe': {}
        }
        # Rate limiting per connection
        self.connection_rates: Dict[WebSocket, Dict] = {}
        # Message rate limit: 100 messages per 10 seconds per connection
        self.RATE_LIMIT_MESSAGES = 100
        self.RATE_LIMIT_WINDOW = 10
    
    async def authenticate_websocket(
        self, 
        websocket: WebSocket,
        session_cookie: Optional[str] = None,
        auth_token_cookie: Optional[str] = None
    ) -> Optional[Dict[str, Any]]:
        """
        Authenticate WebSocket connection using session cookies.
        Returns user dict if authenticated, None otherwise.
        """
        from ..modules.Config import SESSION_TIMEOUT
        from ..modules.App import SESSION_SECRET_KEY
        from ..modules.Security.Security import security_manager
        from itsdangerous import URLSafeTimedSerializer
        from cryptography.fernet import Fernet, InvalidToken
        import hashlib
        import base64
        
        # Check if authentication is required
        auth_required = DashboardConfig.GetConfig("Server", "auth_req")[1]
        if not auth_required:
            configured_username = DashboardConfig.GetConfig("Account", "username")[1]
            return {"username": configured_username, "authenticated": True}
        
        if not session_cookie or not auth_token_cookie:
            return None
        
        # Decrypt and validate session (same logic as SessionMiddleware)
        try:
            serializer = URLSafeTimedSerializer(SESSION_SECRET_KEY)
            signed_payload = serializer.loads(session_cookie, max_age=SESSION_TIMEOUT)
            
            # Decrypt session if encrypted
            if isinstance(signed_payload, str):
                key_bytes = hashlib.sha256(SESSION_SECRET_KEY.encode()).digest()
                fernet = Fernet(base64.urlsafe_b64encode(key_bytes))
                decrypted = fernet.decrypt(base64.urlsafe_b64decode(signed_payload.encode()))
                session_data = json.loads(decrypted.decode())
            else:
                session_data = signed_payload
            
            # Validate session structure
            if "session_id" not in session_data or "username" not in session_data or "auth_token" not in session_data:
                return None
            
            # Verify auth token matches
            if not security_manager.constant_time_compare(auth_token_cookie, session_data.get("auth_token", "")):
                return None
            
            # Check session timeout
            if 'last_activity' in session_data:
                last_activity = session_data['last_activity']
                if datetime.now().timestamp() - last_activity > SESSION_TIMEOUT:
                    return None
            
            return {
                "username": session_data.get("username"),
                "session_id": session_data.get("session_id"),
                "authenticated": True,
                "user_data": session_data.get("user_data")
            }
        except Exception as e:
            logger.warning(f"WebSocket authentication failed: {e}")
            return None
    
    def check_rate_limit(self, websocket: WebSocket) -> bool:
        """Check if connection has exceeded message rate limit"""
        if websocket not in self.connection_rates:
            self.connection_rates[websocket] = {
                'messages': [],
                'last_check': time.time()
            }
        
        now = time.time()
        rate_data = self.connection_rates[websocket]
        
        # Remove old messages outside window
        rate_data['messages'] = [
            msg_time for msg_time in rate_data['messages']
            if now - msg_time < self.RATE_LIMIT_WINDOW
        ]
        
        # Check limit
        if len(rate_data['messages']) >= self.RATE_LIMIT_MESSAGES:
            return False
        
        # Record this message
        rate_data['messages'].append(now)
        return True
    
    def validate_origin(self, origin: Optional[str], host: Optional[str]) -> bool:
        """Validate WebSocket Origin header to prevent CSRF attacks"""
        if not origin:
            # Allow connections without Origin (e.g., from same server)
            return True
        
        try:
            from urllib.parse import urlparse
            origin_host = urlparse(origin).netloc.split(':')[0]
            request_host = host.split(':')[0] if host else None
            
            # Allow same-origin connections
            if origin_host == request_host:
                return True
            
            # Allow localhost variants for development
            localhost_variants = ['localhost', '127.0.0.1', '0.0.0.0']
            if origin_host in localhost_variants and request_host in localhost_variants:
                return True
            
            return False
        except Exception:
            return False
    
    async def connect(self, websocket: WebSocket, channel: str, user: Dict[str, Any]):
        """Accept and register authenticated connection"""
        self.active_connections[channel][websocket] = {
            'user': user,
            'connected_at': time.time(),
            'last_activity': time.time()
        }
        logger.info(f"WebSocket connected: channel={channel}, user={user.get('username')}")
    
    def disconnect(self, websocket: WebSocket, channel: str):
        """Remove connection and cleanup"""
        if channel in self.active_connections and websocket in self.active_connections[channel]:
            user = self.active_connections[channel][websocket].get('user', {})
            del self.active_connections[channel][websocket]
            logger.debug(f"WebSocket disconnected: channel={channel}, user={user.get('username')}")
        
        # Cleanup rate limiting data
        if websocket in self.connection_rates:
            del self.connection_rates[websocket]
    
    async def broadcast(self, channel: str, data: dict, exclude: Optional[WebSocket] = None):
        """Broadcast message to all connections in channel"""
        if channel not in self.active_connections:
            return
        
        disconnected = []
        for connection in list(self.active_connections[channel].keys()):
            if connection == exclude:
                continue
            
            try:
                self.active_connections[channel][connection]['last_activity'] = time.time()
                await connection.send_json(data)
            except Exception as e:
                logger.debug(f"Failed to send to WebSocket: {e}")
                disconnected.append(connection)
        
        # Clean up disconnected clients
        for conn in disconnected:
            self.disconnect(conn, channel)
    
    def get_connection_count(self, channel: str = None) -> int:
        """Get number of active connections"""
        if channel:
            return len(self.active_connections.get(channel, {}))
        return sum(len(conns) for conns in self.active_connections.values())
    
    def get_all_channels(self) -> List[str]:
        """Get list of available channels"""
        return list(self.active_connections.keys())


# Global WebSocket manager instance
ws_manager = SecureWebSocketManager()


@router.websocket("/ws/dashboard")
async def websocket_dashboard(
    websocket: WebSocket,
    session: Optional[str] = Cookie(None, alias="session"),
    authToken: Optional[str] = Cookie(None, alias="authToken")
):
    """
    Secure WebSocket endpoint for real-time dashboard updates.
    Requires valid session authentication via cookies.
    
    Client protocol:
    - Send: {"action": "subscribe", "channel": "configurations"}
    - Send: {"action": "unsubscribe", "channel": "configurations"}
    - Send: {"action": "ping"}
    - Receive: {"type": "configurations", "data": [...]}
    - Receive: {"type": "pong"}
    """
    # Validate Origin header (CSRF protection)
    origin = websocket.headers.get("origin")
    host = websocket.headers.get("host")
    if not ws_manager.validate_origin(origin, host):
        logger.warning(f"WebSocket connection rejected: invalid origin {origin}")
        await websocket.close(code=1008, reason="Invalid origin")
        return
    
    # Authenticate using session cookies
    user = await ws_manager.authenticate_websocket(websocket, session, authToken)
    if not user:
        logger.warning("WebSocket connection rejected: authentication failed")
        await websocket.close(code=1008, reason="Authentication required")
        return
    
    # Check connection rate limit
    from ..modules.Security.Security import security_manager
    identifier = f"ws_connect:{user.get('session_id', 'unknown')}"
    is_limited, _ = security_manager.is_distributed_rate_limited(
        identifier,
        limit=10,  # Max 10 WebSocket connections per minute per user
        window=60
    )
    if is_limited:
        logger.warning(f"WebSocket connection rate limited: {identifier}")
        await websocket.close(code=1008, reason="Too many connections")
        return
    
    # Accept connection
    await websocket.accept()
    
    # Send welcome message
    await websocket.send_json({
        "type": "connected",
        "data": {
            "username": user.get("username"),
            "timestamp": datetime.now().isoformat(),
            "channels": ws_manager.get_all_channels()
        }
    })
    
    subscribed_channels = set()
    
    try:
        while True:
            # Receive message from client
            data = await websocket.receive_json()
            
            # Check message rate limit
            if not ws_manager.check_rate_limit(websocket):
                await websocket.send_json({
                    "type": "error",
                    "message": "Rate limit exceeded"
                })
                continue
            
            action = data.get("action")
            channel = data.get("channel")
            
            if action == "subscribe":
                if channel and channel in ws_manager.active_connections:
                    # Subscribe to channel
                    await ws_manager.connect(websocket, channel, user)
                    subscribed_channels.add(channel)
                    await websocket.send_json({
                        "type": "subscribed",
                        "channel": channel
                    })
                    
                    # Send initial data for the channel
                    await _send_initial_channel_data(websocket, channel, data)
                else:
                    await websocket.send_json({
                        "type": "error",
                        "message": f"Unknown channel: {channel}"
                    })
            
            elif action == "unsubscribe":
                if channel and channel in ws_manager.active_connections:
                    ws_manager.disconnect(websocket, channel)
                    subscribed_channels.discard(channel)
                    await websocket.send_json({
                        "type": "unsubscribed",
                        "channel": channel
                    })
            
            elif action == "ping":
                await websocket.send_json({"type": "pong"})
            
            else:
                await websocket.send_json({
                    "type": "error",
                    "message": f"Unknown action: {action}"
                })
                
    except WebSocketDisconnect:
        logger.debug(f"WebSocket client disconnected: {user.get('username')}")
    except Exception as e:
        logger.error(f"WebSocket error: {e}", exc_info=True)
    finally:
        # Cleanup all subscriptions
        for channel in subscribed_channels:
            ws_manager.disconnect(websocket, channel)


async def _send_initial_channel_data(websocket: WebSocket, channel: str, request_data: dict):
    """Send initial data when client subscribes to a channel"""
    try:
        if channel == "configurations":
            configs = [config.toJson() for config in Configurations.values()]
            await websocket.send_json({
                "type": "configurations",
                "data": configs,
                "timestamp": datetime.now().isoformat()
            })
        
        elif channel == "system_status":
            status_data = await _get_system_status_data()
            await websocket.send_json({
                "type": "system_status",
                "data": status_data,
                "timestamp": datetime.now().isoformat()
            })
        
        elif channel == "peer_list":
            config_name = request_data.get("configurationName")
            if config_name and config_name in Configurations:
                config = Configurations[config_name]
                peers = await config.getPeersList()
                peers_json = [peer.toJson() for peer in peers]
                await websocket.send_json({
                    "type": "peer_list",
                    "configurationName": config_name,
                    "data": peers_json,
                    "timestamp": datetime.now().isoformat()
                })
        
        elif channel == "traffic_data":
            # Traffic data will be pushed via broadcast
            pass
        
    except Exception as e:
        logger.error(f"Error sending initial channel data for {channel}: {e}")


async def _get_system_status_data() -> dict:
    """Get system status data for broadcasting"""
    try:
        cpu_percent = psutil.cpu_percent(interval=0)
        virtual_memory = psutil.virtual_memory()
        swap_memory = psutil.swap_memory()
        
        # Get network interfaces
        net_io = psutil.net_io_counters(pernic=True)
        network_data = {}
        for interface, stats in net_io.items():
            network_data[interface] = {
                'bytes_sent': stats.bytes_sent,
                'bytes_recv': stats.bytes_recv,
                'packets_sent': stats.packets_sent,
                'packets_recv': stats.packets_recv
            }
        
        return {
            'CPU': {
                'cpu_percent': cpu_percent,
                'cpu_count': psutil.cpu_count()
            },
            'Memory': {
                'VirtualMemory': {
                    'total': virtual_memory.total,
                    'available': virtual_memory.available,
                    'percent': virtual_memory.percent,
                    'used': virtual_memory.used
                },
                'SwapMemory': {
                    'total': swap_memory.total,
                    'used': swap_memory.used,
                    'percent': swap_memory.percent
                } if swap_memory.total > 0 else None
            },
            'NetworkInterfaces': network_data
        }
    except Exception as e:
        logger.error(f"Error getting system status: {e}")
        return {}


# Export for use in App.py background tasks
def get_ws_manager() -> SecureWebSocketManager:
    """Get the global WebSocket manager instance"""
    return ws_manager

