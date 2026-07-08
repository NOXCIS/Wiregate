"""Shared helpers used across multiple route submodules.

Extracted from the original core_api.py monolith.
"""
import os
import psutil
import logging
import json
import time
import asyncio
import aiofiles

from ...modules.Core import Configurations

logger = logging.getLogger('wiregate')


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


# ---------------------------------------------------------------------------
# System Status helpers (used by configurations.py and websocket.py)
# ---------------------------------------------------------------------------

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
                from ...modules.Security import execute_awg_command
                for name, config in list(Configurations.items()):
                    if config.get_iface_proto() == "awg" and config.getStatus():
                        if name in network_status:
                            logger.info(f"Enhancing network stats for amneziawg interface: {name}")
                            try:
                                result = await asyncio.to_thread(
                                    execute_awg_command, 'show', name, subcommand='transfer',
                                )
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


# ---------------------------------------------------------------------------
# Config status helpers (used by config-status-stream SSE)
# ---------------------------------------------------------------------------

_config_status_cache = {}
_config_status_cache_ttl = 1.5  # seconds


async def _get_cached_config_status():
    """Return {config_name: is_up} with a short TTL to avoid hammering wg show."""
    current_time = time.time()
    if 'data' in _config_status_cache and 'timestamp' in _config_status_cache:
        if current_time - _config_status_cache['timestamp'] < _config_status_cache_ttl:
            return _config_status_cache['data']

    configs = {}
    for name, config in list(Configurations.items()):
        try:
            configs[name] = await asyncio.to_thread(config.getStatus)
        except Exception:
            configs[name] = False

    _config_status_cache['data'] = configs
    _config_status_cache['timestamp'] = current_time
    return configs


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
