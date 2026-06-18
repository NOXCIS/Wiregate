"""WireGuard configuration bootstrap and lifecycle helpers."""
import asyncio
import logging
import os

from ..DashboardConfig import DashboardConfig
from ..Utilities import RegexMatch, GenerateWireguardPublicKey
from .configuration import Configuration
from .registry import Configurations

logger = logging.getLogger('wiregate')

async def cleanup_orphaned_configurations(existing_config_files: set):
    """
    Clean up database entries for configurations that no longer have corresponding .conf files.
    This handles the edge case where Redis data persists but config files don't (e.g., during development).
    """
    from ..DataBase import get_redis_manager
    
    try:
        redis_manager = await get_redis_manager()
        
        # Get all configuration names from Redis database
        all_config_keys = await redis_manager.get_all_keys()
        
        # Extract configuration names from Redis keys
        db_config_names = set()
        for key in all_config_keys:
            # Keys are in format: wiregate:{config_name}:{peer_id}
            # or wiregate:{config_name}_restrict_access:{peer_id}
            if key.startswith('wiregate:'):
                parts = key.split(':')
                if len(parts) >= 2:
                    config_name = parts[1]
                    # Remove _restrict_access suffix if present
                    if config_name.endswith('_restrict_access'):
                        config_name = config_name.replace('_restrict_access', '')
                    db_config_names.add(config_name)
        
        # Find orphaned configurations (exist in DB but not in files)
        orphaned_configs = db_config_names - existing_config_files
        
        if orphaned_configs:
            logger.info(f"Found {len(orphaned_configs)} orphaned configuration(s) in database: {list(orphaned_configs)}")
            logger.info("Cleaning up orphaned database entries...")
            
            for config_name in orphaned_configs:
                try:
                    # Delete all keys for this configuration
                    keys_to_delete = []
                    for key in all_config_keys:
                        if key.startswith(f'wiregate:{config_name}:') or key.startswith(f'wiregate:{config_name}_restrict_access:'):
                            keys_to_delete.append(key)
                    
                    if keys_to_delete:
                        redis_manager.delete_keys(keys_to_delete)
                        logger.info(f"Cleaned up {len(keys_to_delete)} database entries for orphaned config: {config_name}")
                
                except Exception as e:
                    logger.error(f"Error cleaning up orphaned config {config_name}: {e}")
            
            logger.info("Orphaned configuration cleanup completed.")
        else:
            logger.info("No orphaned configurations found in database.")
            
    except Exception as e:
        logger.error(f"Error during orphaned configuration cleanup: {e}")

async def InitWireguardConfigurationsList(startup: bool = False):
    # Database migrations are now handled in the main application startup
    # This function focuses on configuration initialization
    
    wg_conf_path = DashboardConfig.GetConfig("Server", "wg_conf_path")[1]
    logger.info(f"Loading WireGuard configurations from: {wg_conf_path}")
    
    try:
        confs = os.listdir(wg_conf_path)
    except Exception as e:
        logger.error(f"Failed to list directory {wg_conf_path}: {e}")
        return
    
    confs.sort()
    
    # Get list of existing configuration files (without .conf extension)
    existing_config_files = set()
    for i in confs:
        if RegexMatch("^(.{1,}).(conf)$", i):
            existing_config_files.add(i.replace('.conf', ''))
    
    logger.info(f"Found {len(existing_config_files)} configuration file(s)")
    
    # Clean up database entries for configurations that no longer have files
    if startup:
        await cleanup_orphaned_configurations(existing_config_files)
    
    # Load configurations from existing files using async factory
    loaded_count = 0
    failed_count = 0
    for i in confs:
        if RegexMatch("^(.{1,}).(conf)$", i):
            config_name = i.replace('.conf', '')
            try:
                if config_name in Configurations.keys():
                    if Configurations[config_name].configurationFileChanged():
                        logger.info(f"Reloading configuration: {config_name}")
                        Configurations[config_name] = await Configuration.create_async(config_name)
                        loaded_count += 1
                else:
                    logger.info(f"Loading configuration: {config_name}")
                    Configurations[config_name] = await Configuration.create_async(config_name, startup=startup)
                    loaded_count += 1
                    logger.info(f"✓ Successfully loaded configuration: {config_name}")
            except Configuration.InvalidConfigurationFileException as e:
                logger.error(f"{config_name} has an invalid configuration file: {e}")
                failed_count += 1
            except Exception as e:
                logger.error(f"Failed to load configuration {config_name}: {e}", exc_info=True)
                failed_count += 1
    
    logger.info(f"Configuration loading complete: {loaded_count} loaded, {failed_count} failed")

def refresh_all_public_keys():
    """Force refresh public keys for all configurations"""
    logger.info("Refreshing public keys for all configurations...")
    refreshed_count = 0
    for config_name, config in Configurations.items():
        if config.PrivateKey and not config.PublicKey:
            logger.info(f"Refreshing public key for configuration: {config_name}")
            config.PublicKey = config.__getPublicKey()
            refreshed_count += 1
        elif config.PrivateKey and config.PublicKey:
            # Test if the existing public key is valid by regenerating it
            success, new_public_key = GenerateWireguardPublicKey(config.PrivateKey)
            if success and new_public_key and new_public_key != config.PublicKey:
                logger.warning(f"Public key mismatch for {config_name}, updating...")
                config.PublicKey = new_public_key
                refreshed_count += 1
    
    logger.info(f"Refreshed public keys for {refreshed_count} configurations")
    return refreshed_count

async def InitRateLimits():
    """Reapply rate limits for all peers across all interfaces"""
    logger = logging.getLogger('wiregate')
    try:
        for config_name, config in Configurations.items():
            logger.debug(f"Processing rate limits for configuration: {config_name}")
            try:
                # Get all peers with rate limits
                all_peers = await config.db.get_peers()
                rate_limited_peers = [
                    peer for peer in all_peers 
                    if (peer.get('upload_rate_limit', 0) > 0 or peer.get('download_rate_limit', 0) > 0)
                ]
                
                logger.debug(f"Found {len(rate_limited_peers)} rate-limited peers for {config_name}")
                
                for peer in rate_limited_peers:
                    try:
                        # Skip if missing required data
                        if not peer.get('id') or not peer.get('allowed_ip'):
                            logger.warning(f"Skipping peer {peer.get('id')} - missing required data")
                            continue
                            
                        # Execute traffic-weir command to reapply limits
                        cmd = [
                            './traffic-weir',
                            '-interface', config.Name,
                            '-peer', peer['id'],
                            '-upload-rate', str(peer.get('upload_rate_limit', 0)),
                            '-download-rate', str(peer.get('download_rate_limit', 0)),
                            '-protocol', config.Protocol,
                            '-scheduler', peer.get('scheduler_type', 'htb'),
                            '-allowed-ips', peer['allowed_ip']
                        ]
                        
                        logger.debug(f"Executing command: {' '.join(cmd)}")
                        process = await asyncio.create_subprocess_exec(
                            *cmd, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
                        )
                        stdout, stderr = await process.communicate()
                        
                        if process.returncode != 0:
                            logger.error(f"Failed to reapply rate limits for peer {peer['id']} on {config.Name}: {stderr.decode()}")
                        else:
                            logger.debug(f"Successfully applied rate limits for peer {peer['id']} on {config.Name}")
                            
                    except Exception as e:
                        logger.error(f"Error reapplying rate limits for peer {peer['id']} on {config.Name}: {str(e)}")
                    
            except Exception as e:
                logger.error(f"Error processing rate limits for configuration {config_name}: {str(e)}")
                    
    except Exception as e:
        logger.error(f"Error initializing rate limits: {str(e)}")


async def InitTlsPipeServers():
    """Auto-start the shared TLS pipe server from persisted routes"""
    logger = logging.getLogger('wiregate')
    logger.info("Checking for TCP tunnel server to auto-start...")
    
    try:
        from ..WgTcpTunnelManager import get_wgtcptunnel_manager
        
        # Initialize the manager - this loads routes from database automatically
        manager = get_wgtcptunnel_manager()
        status = manager.get_status()
        
        route_count = status.get('route_count', 0)
        if route_count > 0:
            running_count = status.get('running_count', 0)
            logger.info(f"✓ TCP tunnel: {route_count} route(s) configured, {running_count} running")
        else:
            logger.info("No TCP tunnel routes configured")
            
    except ImportError as e:
        logger.warning(f"TLS pipe module not available: {e}")
    except Exception as e:
        logger.error(f"Error initializing TLS pipe server: {str(e)}")


async def StopAllTlsPipeServers():
    """Stop the TCP tunnel servers (for shutdown)"""
    logger = logging.getLogger('wiregate')
    try:
        from ..WgTcpTunnelManager import get_wgtcptunnel_manager
        manager = get_wgtcptunnel_manager()
        results = manager.stop_all()
        logger.info(f"Stopped TCP tunnel servers: {len(results)} stopped")
    except ImportError:
        pass  # Module not available
    except Exception as e:
        logger.error(f"Error stopping TLS pipe server: {str(e)}")

