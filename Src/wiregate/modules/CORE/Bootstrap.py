"""WireGuard configuration bootstrap and lifecycle helpers."""
import asyncio
import logging
import os

from ..Config.DashboardConfig import DashboardConfig
from ..Utilities import RegexMatch, GenerateWireguardPublicKey
from .Configuration import Configuration
from .Registry import Configurations, rebuild_configuration_indexes

logger = logging.getLogger('wiregate')

async def cleanup_orphaned_configurations(existing_config_files: set):
    """
    Clean up database entries for configurations that no longer have corresponding .conf files.
    This handles the edge case where Redis data persists but config files don't (e.g., during development).
    """
    from ..DataBase.Accessors import get_db
    
    try:
        redis_manager = await get_db()
        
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
                        await redis_manager.delete_keys(keys_to_delete)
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
    
    rebuild_configuration_indexes()
    logger.info(f"Configuration loading complete: {loaded_count} loaded, {failed_count} failed")

def refresh_all_public_keys():
    """Force refresh public keys for all configurations"""
    logger.info("Refreshing public keys for all configurations...")
    refreshed_count = 0
    # Snapshot the shared Configurations dict: a concurrent add/delete request
    # mutates it mid-iteration otherwise, raising "dictionary changed size
    # during iteration" (HTTP 500).  The config objects themselves stay live.
    for config_name, config in list(Configurations.items()):
        if config.PrivateKey and not config.PublicKey:
            logger.info(f"Refreshing public key for configuration: {config_name}")
            config.PublicKey = config._getPublicKey()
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
    """Reapply rate limits for all peers across all interfaces."""
    from .TrafficWeir import reapply_rate_limits_batch

    async def _reapply_for_config(config_name, config):
        try:
            logger.debug(f"Processing rate limits for configuration: {config_name}")
            all_peers = await config.db.get_peers()
            rate_limited_peers = [
                peer for peer in all_peers
                if (peer.get('upload_rate_limit', 0) > 0 or peer.get('download_rate_limit', 0) > 0)
            ]

            if not rate_limited_peers:
                logger.debug(f"No rate-limited peers for {config_name}")
                return

            logger.info(
                "Reapplying rate limits for %d peer(s) on %s via batch traffic-weir",
                len(rate_limited_peers),
                config_name,
            )
            success, message = await reapply_rate_limits_batch(config, rate_limited_peers)
            if success:
                logger.info(message)
            else:
                logger.error(
                    "Failed to batch reapply rate limits for %s: %s",
                    config_name,
                    message,
                )
        except Exception as e:
            logger.error(f"Error processing rate limits for configuration {config_name}: {str(e)}")

    try:
        await asyncio.gather(
            *[
                _reapply_for_config(config_name, config)
                for config_name, config in list(Configurations.items())
            ],
            return_exceptions=True,
        )
    except Exception as e:
        logger.error(f"Error initializing rate limits: {str(e)}")


async def InitTlsPipeServers():
    """Auto-start the shared TLS pipe server from persisted routes"""
    logger = logging.getLogger('wiregate')
    logger.info("Checking for TCP tunnel server to auto-start...")
    
    try:
        from ..Utilities.WgTcpTunnelManager import get_wgtcptunnel_manager
        
        # Initialize the manager and load persisted routes on the uvicorn
        # event loop (not inside asyncio.run()) so asyncpg connections stay
        # on their owning loop.
        manager = get_wgtcptunnel_manager()
        await manager.load_routes()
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
        from ..Utilities.WgTcpTunnelManager import get_wgtcptunnel_manager
        manager = get_wgtcptunnel_manager()
        results = manager.stop_all()
        logger.info(f"Stopped TCP tunnel servers: {len(results)} stopped")
    except ImportError:
        pass  # Module not available
    except Exception as e:
        logger.error(f"Error stopping TLS pipe server: {str(e)}")


async def InitCloudflareTunnels():
    """Auto-start cloudflared and reconcile Cloudflare tunnel routes on startup"""
    logger = logging.getLogger('wiregate')
    logger.info("Checking for Cloudflare tunnels to auto-start...")

    try:
        from ..Utilities.CloudflareTunnelManager import get_cloudflare_manager

        # Load persisted routes and re-spawn cloudflared on the uvicorn event
        # loop (same rationale as WgTcpTunnelManager.load_routes).
        manager = get_cloudflare_manager()
        await manager.load_tunnels()
        status = manager.get_status()

        route_count = status.get('route_count', 0)
        cf_running = status.get('cloudflared', {}).get('running', False)
        if route_count > 0:
            logger.info(f"✓ Cloudflare tunnels: {route_count} route(s) configured, cloudflared running={cf_running}")
        else:
            logger.info("No Cloudflare tunnel routes configured")

    except ImportError as e:
        logger.warning(f"Cloudflare tunnel module not available: {e}")
    except Exception as e:
        logger.error(f"Error initializing Cloudflare tunnels: {str(e)}")


async def StopCloudflared():
    """Stop the managed cloudflared process (for shutdown)"""
    logger = logging.getLogger('wiregate')
    try:
        from ..Utilities.CloudflareTunnelManager import get_cloudflare_manager
        manager = get_cloudflare_manager()
        result = manager.stop_all()
        logger.info(f"cloudflared stop result: {result.get('success')}")
    except ImportError:
        pass  # Module not available
    except Exception as e:
        logger.error(f"Error stopping cloudflared: {str(e)}")
