"""
Dashboard module - Background tasks and thread management
Now uses async tasks instead of traditional threads for FastAPI

See Docs/ARCHITECTURE.md for detailed async task lifecycle documentation
"""
import logging
import asyncio
from typing import Dict, Any, Optional, List
from datetime import datetime

import time

logger = logging.getLogger(__name__)

from wiregate.modules.Async import thread_pool, process_pool
from wiregate.modules.Core import Configurations
from wiregate.modules.Jobs import AllPeerJobs


class PeerDataCache:
    """Lazy TTL cache for per-config WireGuard stats.  Only refreshes on read,
    and only if the cached value is older than ttl_seconds.

    Thread safety: uses an asyncio.Lock to guard the timestamp dict plus a
    per-config _refreshing set to prevent duplicate concurrent refreshes of
    the same config (closing the TOCTOU window between the staleness check
    and the actual refresh)."""

    def __init__(self, ttl_seconds: float = 5.0):
        self._ttl = ttl_seconds
        self._timestamps: Dict[str, float] = {}
        self._refreshing: set = set()
        self._lock = asyncio.Lock()

    async def _needs_refresh(self, config_name: str) -> bool:
        now = time.monotonic()
        last = self._timestamps.get(config_name, 0)
        return (now - last) >= self._ttl

    async def refresh_if_stale(self, config) -> None:
        """Refresh transfer/handshake/endpoint data for a config if the cache is stale.

        Uses a double-checked locking pattern: checks staleness without the
        lock first (fast path), then re-checks under the lock to avoid a
        TOCTOU race where two callers both see a stale cache and both kick
        off a refresh.  A per-config _refreshing set prevents two lock-
        holders from refreshing the same config concurrently."""
        name = config.Name

        # A read-through stats cache must NEVER mutate interface state.
        # refreshPeersStatsAsync (and legacy getPeers*Async wrappers) contain a
        # self-healing side effect:
        #     if not self.getStatus():
        #         self.toggleConfiguration()
        # which brings a DOWN interface UP.  The pre-optimization background
        # poller avoided this by only ever polling already-up configs
        # (active_configs = [c for c in Configurations.values() if c.getStatus()]).
        # The on-demand cache replaced that loop but lost the filter, so a plain
        # getWireguardConfigurationInfo call on a DOWN config silently toggled it
        # UP — inverting the very next explicit toggleConfiguration() and breaking
        # the AWG/WG toggle flow.  Restore the UP-only invariant here.
        try:
            if not config.getStatus():
                return
        except Exception:
            return

        # Fast path — avoid lock contention when cache is fresh
        if not await self._needs_refresh(name):
            return

        async with self._lock:
            # Double-check under lock (another caller may have already
            # refreshed while we were waiting)
            if not await self._needs_refresh(name):
                return
            if name in self._refreshing:
                return  # Another coroutine is already refreshing this config
            self._refreshing.add(name)

        # Run the actual refresh outside the lock to allow concurrent reads
        # for *different* configs
        try:
            if hasattr(config, 'refreshPeersStatsAsync'):
                await config.refreshPeersStatsAsync()
            elif hasattr(config, 'getPeersTransferAsync'):
                await config.getPeersTransferAsync()
            else:
                await asyncio.to_thread(config.getPeersTransfer)
        except Exception:
            pass  # Individual method failures shouldn't block others

        async with self._lock:
            self._refreshing.discard(name)
            self._timestamps[name] = time.monotonic()

        if hasattr(config, 'invalidatePeers'):
            config.invalidatePeers()


# Create a module-level singleton
_peer_data_cache = PeerDataCache(ttl_seconds=5.0)


def get_peer_data_cache() -> PeerDataCache:
    return _peer_data_cache


# Global list to track async background tasks
_background_tasks: List[asyncio.Task] = []

# Track metrics for each background task
_task_metrics: Dict[str, Dict[str, Any]] = {
    'background_task_2': {
        'iterations': 0,
        'last_success': None,
        'last_error': None,
        'error_count': 0,
        'start_time': None
    },
    'background_task_3': {
        'iterations': 0,
        'last_success': None,
        'last_error': None,
        'error_count': 0,
        'start_time': None
    },
    'websocket_broadcast': {
        'iterations': 0,
        'last_success': None,
        'last_error': None,
        'error_count': 0,
        'start_time': None
    }
}

from wiregate.modules.Metrics.decorators import track_task_execution
from wiregate.modules.Logger import log_with_context

def _job_is_actionable(job, now: datetime) -> bool:
    """Check if a job needs evaluation right now without needing peer data."""
    # Check expiry
    if job.ExpireDate:
        try:
            expire_dt = datetime.strptime(job.ExpireDate, "%Y-%m-%d %H:%M:%S")
            if now > expire_dt:
                return False
        except (ValueError, TypeError):
            pass

    # Weekly jobs: always run so _runWeeklyJob can detect when a
    # currently-restricted peer falls outside the schedule window
    # and needs to be unrestricted (the pre-filter must not hide the
    # job just because today is outside the window).
    if job.Field == "weekly":
        return True

    # Data-usage jobs: always potentially actionable (need peer data)
    if job.Field in ("total_receive", "total_sent", "total_data"):
        return True

    # Date-based jobs: check if target date has arrived
    try:
        target_dt = datetime.strptime(job.Value, "%Y-%m-%d %H:%M:%S")
        if job.Operator == "lgt" and now <= target_dt:
            return False  # Not yet reached
        if job.Operator == "lst" and now >= target_dt:
            return False  # Already passed
        if job.Operator == "eq" and now.date() != target_dt.date():
            return False  # Not today
    except (ValueError, TypeError):
        return False  # Invalid date format, skip

    return True


@track_task_execution("background_task_2_peer_jobs")
async def peerJobScheduleBackgroundThread() -> None:
    """Async background task for peer job scheduling (narrowed: only active jobs)"""
    task_key = 'background_task_2'
    _task_metrics[task_key]['start_time'] = datetime.utcnow().isoformat()
    
    logger.info("Background Task #2 Started (async)")
    await asyncio.sleep(10)
    
    while True:
        try:
            await AllPeerJobs._ensure_initialized()

            # Find jobs that actually need evaluation right now
            now = datetime.now()
            actionable_jobs = []
            for job in AllPeerJobs.Jobs:
                if _job_is_actionable(job, now):
                    actionable_jobs.append(job)

            if actionable_jobs:
                # Only refresh configs that have actionable jobs
                affected_configs = set(j.Configuration for j in actionable_jobs)
                for cfg_name in affected_configs:
                    if cfg_name in Configurations:
                        config = Configurations[cfg_name]
                        await config.getPeersList()

                # Run only the actionable jobs via swap-and-restore
                original_jobs = AllPeerJobs.Jobs
                AllPeerJobs.Jobs = actionable_jobs
                try:
                    await AllPeerJobs.runJob()
                finally:
                    # Reload full job list from DB (deletions may have already
                    # called __getJobs, but we ensure consistency here)
                    await AllPeerJobs._PeerJobs__getJobs()

            # Update metrics on successful iteration
            _task_metrics[task_key]['iterations'] += 1
            _task_metrics[task_key]['last_success'] = datetime.utcnow().isoformat()
            _task_metrics[task_key]['last_error'] = None

        except asyncio.CancelledError:
            logger.info("Background Task #2 cancelled")
            log_with_context(
                logger, logging.INFO,
                "Background task cancelled",
                event_type="task_cancelled",
                task_name="background_task_2_peer_jobs"
            )
            break
        except Exception as e:
            _task_metrics[task_key]['error_count'] += 1
            _task_metrics[task_key]['last_error'] = {
                'message': str(e),
                'type': type(e).__name__,
                'timestamp': datetime.utcnow().isoformat()
            }
            logger.error(f"Background Task #2 error: {str(e)}")
            log_with_context(
                logger, logging.ERROR,
                "Background task error",
                event_type="task_error",
                task_name="background_task_2_peer_jobs",
                error=str(e),
                error_type=type(e).__name__
            )
        
        await asyncio.sleep(15)


@track_task_execution("background_task_3_cps_adaptation")
async def cpsAdaptationBackgroundThread() -> None:
    """Async background task for periodic CPS pattern adaptation (daily)"""
    task_key = 'background_task_3'
    _task_metrics[task_key]['start_time'] = datetime.utcnow().isoformat()
    
    logger.info("Background Task #3 Started - CPS Pattern Adaptation (async)")
    await asyncio.sleep(60)  # Wait 1 minute after startup
    
    # Run every 24 hours (86400 seconds / 10 second intervals = 8640 iterations)
    adaptation_counter = 0
    daily_interval = 8640  # 24 hours
    
    while True:
        try:
            adaptation_counter += 1
            
            # Run periodic adaptation check daily
            if adaptation_counter >= daily_interval:
                try:
                    # Get all AWG configurations with CPS enabled
                    awg_configs = [
                        c for c in list(Configurations.values())
                        if c.get_iface_proto() == "awg" and 
                           (c.I1 or c.I2 or c.I3 or c.I4 or c.I5) and
                           c.cps_adaptation
                    ]
                    
                    if awg_configs:
                        logger.info(f"Running periodic CPS adaptation for {len(awg_configs)} configurations")
                        # Run adaptation for all configs in parallel
                        results = await asyncio.gather(
                            *[asyncio.to_thread(c.periodic_cps_adaptation) for c in awg_configs],
                            return_exceptions=True
                        )
                        
                        adapted_count = sum(1 for r in results if r and not isinstance(r, Exception))
                        if adapted_count > 0:
                            logger.info(f"Periodic CPS adaptation: {adapted_count} configurations adapted")
                        
                        # Log any errors
                        for i, result in enumerate(results):
                            if isinstance(result, Exception):
                                logger.error(f"Error in periodic adaptation for {awg_configs[i].Name}: {result}")
                    
                    adaptation_counter = 0
                    # Update metrics on successful adaptation cycle
                    _task_metrics[task_key]['iterations'] += 1
                    _task_metrics[task_key]['last_success'] = datetime.utcnow().isoformat()
                    _task_metrics[task_key]['last_error'] = None
                except Exception as e:
                    _task_metrics[task_key]['error_count'] += 1
                    _task_metrics[task_key]['last_error'] = {
                        'message': str(e),
                        'type': type(e).__name__,
                        'timestamp': datetime.utcnow().isoformat()
                    }
                    logger.error(f"Periodic CPS adaptation error: {str(e)}")
            else:
                # Update metrics for each iteration (even if not running adaptation)
                _task_metrics[task_key]['iterations'] += 1
                _task_metrics[task_key]['last_success'] = datetime.utcnow().isoformat()
                    
        except asyncio.CancelledError:
            logger.info("Background Task #3 cancelled")
            log_with_context(
                logger, logging.INFO,
                "Background task cancelled",
                event_type="task_cancelled",
                task_name="background_task_3_cps_adaptation"
            )
            break
        except Exception as e:
            _task_metrics[task_key]['error_count'] += 1
            _task_metrics[task_key]['last_error'] = {
                'message': str(e),
                'type': type(e).__name__,
                'timestamp': datetime.utcnow().isoformat()
            }
            logger.error(f"Background Task #3 unexpected error: {str(e)}")
            log_with_context(
                logger, logging.ERROR,
                "Background task error",
                event_type="task_error",
                task_name="background_task_3_cps_adaptation",
                error=str(e),
                error_type=type(e).__name__
            )
        
        await asyncio.sleep(10)


@track_task_execution("websocket_broadcast")
async def websocketBroadcastThread() -> None:
    """
    Background task for WebSocket real-time updates.
    Broadcasts configuration status and system status to subscribed clients.
    """
    import psutil
    task_key = 'websocket_broadcast'
    _task_metrics[task_key]['start_time'] = datetime.utcnow().isoformat()
    
    logger.info("WebSocket Broadcast Task Started (async)")
    await asyncio.sleep(5)  # Wait for other services to initialize
    
    # Import WebSocket manager
    from wiregate.routes.core_api import get_ws_manager
    from wiregate.routes.core._helpers import _get_cached_config_status
    
    # Track last broadcast data to only send on changes
    last_config_status = {}
    broadcast_counter = 0

    async def _broadcast_traffic_for_config(name, config):
        try:
            await _peer_data_cache.refresh_if_stale(config)
            peers = await config.getPeersList()
            traffic_data = []
            for peer in peers:
                traffic_data.append({
                    'id': peer.id,
                    'cumu_receive': peer.cumu_receive if hasattr(peer, 'cumu_receive') else 0,
                    'cumu_sent': peer.cumu_sent if hasattr(peer, 'cumu_sent') else 0,
                    'latest_handshake': peer.latest_handshake if hasattr(peer, 'latest_handshake') else None
                })

            await ws_manager.broadcast('traffic_data', {
                'type': 'traffic_data',
                'configurationName': name,
                'data': traffic_data,
                'timestamp': datetime.utcnow().isoformat()
            })
        except Exception as e:
            logger.debug(f"Error broadcasting traffic data for {name}: {e}")
    
    while True:
        try:
            ws_manager = get_ws_manager()
            
            # Only broadcast if there are active connections
            total_connections = ws_manager.get_connection_count()
            
            if total_connections > 0:
                # Broadcast configuration status every 2 seconds
                if ws_manager.get_connection_count('configurations') > 0:
                    configs_up = await _get_cached_config_status()
                    current_status = {}
                    for name, is_up in configs_up.items():
                        config = Configurations.get(name)
                        if config is None:
                            continue
                        try:
                            current_status[name] = {
                                'Status': is_up,
                                'Name': name,
                                'ConnectedPeers': config.ConnectedPeers if hasattr(config, 'ConnectedPeers') else 0,
                                'TotalReceive': config.TotalReceive if hasattr(config, 'TotalReceive') else 0,
                                'TotalSent': config.TotalSent if hasattr(config, 'TotalSent') else 0
                            }
                        except Exception as e:
                            logger.debug(f"Error getting config status for {name}: {e}")
                    
                    # Only broadcast if status changed
                    if current_status != last_config_status:
                        await ws_manager.broadcast('configurations', {
                            'type': 'configurations_update',
                            'data': current_status,
                            'timestamp': datetime.utcnow().isoformat()
                        })
                        last_config_status = current_status.copy()
                
                # Broadcast system status every 2 seconds (when subscribed)
                if ws_manager.get_connection_count('system_status') > 0:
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
                        
                        system_status = {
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
                        
                        await ws_manager.broadcast('system_status', {
                            'type': 'system_status',
                            'data': system_status,
                            'timestamp': datetime.utcnow().isoformat()
                        })
                    except Exception as e:
                        logger.debug(f"Error broadcasting system status: {e}")
                
                # Broadcast traffic data every 2 seconds
                if ws_manager.get_connection_count('traffic_data') > 0:
                    configs_up = await _get_cached_config_status()
                    traffic_tasks = [
                        _broadcast_traffic_for_config(name, config)
                        for name, config in list(Configurations.items())
                        if configs_up.get(name, False)
                    ]
                    if traffic_tasks:
                        await asyncio.gather(*traffic_tasks, return_exceptions=True)
            
            # Update metrics
            broadcast_counter += 1
            _task_metrics[task_key]['iterations'] = broadcast_counter
            _task_metrics[task_key]['last_success'] = datetime.utcnow().isoformat()
            _task_metrics[task_key]['last_error'] = None
            
            # Wait 2 seconds between broadcasts
            await asyncio.sleep(2)
            
        except asyncio.CancelledError:
            logger.info("WebSocket Broadcast Task cancelled")
            log_with_context(
                logger, logging.INFO,
                "Background task cancelled",
                event_type="task_cancelled",
                task_name="websocket_broadcast"
            )
            break
        except Exception as e:
            _task_metrics[task_key]['error_count'] += 1
            _task_metrics[task_key]['last_error'] = {
                'message': str(e),
                'type': type(e).__name__,
                'timestamp': datetime.utcnow().isoformat()
            }
            logger.error(f"WebSocket Broadcast Task error: {str(e)}")
            await asyncio.sleep(5)  # Wait longer on error


async def startThreads() -> None:
    """Start thread pools and create async background tasks"""
    # Start thread pool for I/O operations
    thread_pool.start_pool()
    logger.info("Thread pool started with 20 workers")
    
    # Start process pool for CPU-intensive operations
    try:
        process_pool.start_pool()
        if process_pool.pool is not None:
            logger.info("Process pool (thread-based) started with workers")
        else:
            logger.warning("Process pool is disabled - will run tasks in main thread")
    except Exception as e:
        logger.error(f"Failed to start process pool: {e}")
        logger.warning("Continuing without process pool")
    
    # Create async background tasks
    loop = asyncio.get_running_loop()
    task2 = loop.create_task(peerJobScheduleBackgroundThread())
    _background_tasks.append(task2)
    task3 = loop.create_task(cpsAdaptationBackgroundThread())
    _background_tasks.append(task3)
    task4 = loop.create_task(websocketBroadcastThread())
    _background_tasks.append(task4)
    logger.info("Async background tasks created (3 tasks including WebSocket broadcast)")


async def stopThreads() -> None:
    """Stop async tasks, thread pool and process pool"""
    # Cancel async background tasks
    for task in _background_tasks:
        if not task.done():
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
    _background_tasks.clear()
    logger.info("Background tasks stopped")
    
    # Stop thread pool
    try:
        thread_pool.stop_pool()
        logger.info("Thread pool stopped")
    except Exception as e:
        logger.error(f"Error stopping thread pool: {e}")
    
    # Stop process pool
    try:
        process_pool.stop_pool()
        logger.info("Process pool stopped")
    except Exception as e:
        logger.error(f"Error stopping process pool: {e}")


def get_background_task_status() -> Dict[str, Any]:
    """Get status of all background tasks for health checks with detailed metrics"""
    task_status: Dict[str, Any] = {}
    
    task_configs = [
        (1, 'background_task_2', 'Peer Job Scheduling'),
        (2, 'background_task_3', 'CPS Pattern Adaptation')
    ]
    
    for idx, task_key, task_name in task_configs:
        if len(_background_tasks) >= idx:
            task = _background_tasks[idx - 1]
            metrics = _task_metrics.get(task_key, {})
            
            # Calculate uptime if start_time is available
            uptime_seconds: Optional[float] = None
            if metrics.get('start_time'):
                try:
                    start_dt = datetime.fromisoformat(metrics['start_time'])
                    uptime_seconds = (datetime.utcnow() - start_dt).total_seconds()
                except (ValueError, TypeError):
                    pass
            
            task_status[task_key] = {
                'name': task_name,
                'running': not task.done(),
                'crashed': task.done() and task.exception() is not None,
                'exception': str(task.exception()) if task.done() and task.exception() else None,
                'metrics': {
                    'iterations': metrics.get('iterations', 0),
                    'error_count': metrics.get('error_count', 0),
                    'last_success': metrics.get('last_success'),
                    'last_error': metrics.get('last_error'),
                    'start_time': metrics.get('start_time'),
                    'uptime_seconds': uptime_seconds
                }
            }
    
    return task_status


# Export what FastAPI needs
__all__ = ['startThreads', 'stopThreads', 'get_background_task_status', 'PeerDataCache', 'get_peer_data_cache']
