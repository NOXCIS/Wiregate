"""Cross-worker coordination via Redis pub/sub (multi-worker uvicorn)."""
import asyncio
import json
import logging
import os
from typing import Any, Dict, Optional

from ..Config import redis_host, redis_port, redis_db, redis_password, DASHBOARD_TYPE

logger = logging.getLogger('wiregate')

WS_BROADCAST_CHANNEL = 'wiregate:ws:broadcast'
CONFIG_INVALIDATE_CHANNEL = 'wiregate:config:invalidate'

_worker_id = str(os.getpid())
_enabled = False
_subscriber_task: Optional[asyncio.Task] = None
_pubsub = None
_redis_client = None


def is_coordination_enabled() -> bool:
    return _enabled


def sync_redis_available() -> bool:
    """Sync Redis ping for pre-uvicorn worker count validation."""
    try:
        import redis as sync_redis
        client = sync_redis.Redis(
            host=redis_host,
            port=redis_port,
            db=redis_db,
            password=redis_password or None,
            decode_responses=True,
            socket_connect_timeout=3,
            socket_timeout=3,
        )
        client.ping()
        return True
    except Exception as exc:
        logger.debug("Redis unavailable for worker coordination: %s", exc)
        return False


async def _get_redis_client():
    global _redis_client
    if _redis_client is not None:
        return _redis_client
    from ..DataBase.Accessors import get_db
    manager = await get_db()
    if hasattr(manager, '_get_redis'):
        _redis_client = await manager._get_redis()
        return _redis_client
    if getattr(manager, 'redis', None):
        import redis.asyncio as aioredis
        _redis_client = aioredis.Redis(connection_pool=manager.redis)
        return _redis_client
    return None


async def init_worker_coordination() -> bool:
    """Subscribe to cross-worker channels; returns True when coordination is active."""
    global _enabled, _subscriber_task, _pubsub

    if DASHBOARD_TYPE.lower() != 'scale' and not sync_redis_available():
        logger.debug("Worker coordination disabled (simple mode without Redis)")
        return False

    try:
        client = await _get_redis_client()
        if client is None:
            logger.warning("Worker coordination disabled: Redis client unavailable")
            return False
        await client.ping()
        _pubsub = client.pubsub(ignore_subscribe_messages=True)
        await _pubsub.subscribe(WS_BROADCAST_CHANNEL, CONFIG_INVALIDATE_CHANNEL)
        _enabled = True
        _subscriber_task = asyncio.create_task(_subscriber_loop(), name='worker_coordination')
        logger.info(
            "Worker coordination enabled (pid=%s, channels=%s, %s)",
            _worker_id,
            WS_BROADCAST_CHANNEL,
            CONFIG_INVALIDATE_CHANNEL,
        )
        return True
    except Exception as exc:
        logger.warning("Worker coordination init failed: %s", exc)
        _enabled = False
        return False


async def shutdown_worker_coordination() -> None:
    global _enabled, _subscriber_task, _pubsub, _redis_client

    _enabled = False
    if _subscriber_task and not _subscriber_task.done():
        _subscriber_task.cancel()
        try:
            await _subscriber_task
        except asyncio.CancelledError:
            pass
    _subscriber_task = None

    if _pubsub is not None:
        try:
            await _pubsub.unsubscribe(WS_BROADCAST_CHANNEL, CONFIG_INVALIDATE_CHANNEL)
            await _pubsub.close()
        except Exception as exc:
            logger.debug("Worker coordination pubsub close: %s", exc)
    _pubsub = None
    _redis_client = None


async def publish_ws_broadcast(channel: str, data: dict) -> None:
    if not _enabled:
        return
    try:
        client = await _get_redis_client()
        if client is None:
            return
        envelope = {
            'origin': _worker_id,
            'channel': channel,
            'data': data,
        }
        await client.publish(WS_BROADCAST_CHANNEL, json.dumps(envelope))
    except Exception as exc:
        logger.debug("WS broadcast publish failed: %s", exc)


async def publish_config_invalidation(config_name: Optional[str] = None) -> None:
    if not _enabled:
        return
    try:
        client = await _get_redis_client()
        if client is None:
            return
        payload = {'origin': _worker_id, 'config_name': config_name}
        await client.publish(CONFIG_INVALIDATE_CHANNEL, json.dumps(payload))
    except Exception as exc:
        logger.debug("Config invalidation publish failed: %s", exc)


async def notify_configuration_changed(config_name: Optional[str] = None) -> None:
    """Publish config cache invalidation to peer workers."""
    await publish_config_invalidation(config_name)


async def _subscriber_loop() -> None:
    while _enabled and _pubsub is not None:
        try:
            message = await _pubsub.get_message(timeout=1.0)
            if not message or message.get('type') != 'message':
                continue
            channel = message.get('channel')
            if isinstance(channel, bytes):
                channel = channel.decode()
            raw = message.get('data')
            if isinstance(raw, bytes):
                raw = raw.decode()
            try:
                payload = json.loads(raw)
            except (TypeError, json.JSONDecodeError):
                continue
            await _handle_message(channel, payload)
        except asyncio.CancelledError:
            break
        except Exception as exc:
            logger.debug("Worker coordination subscriber error: %s", exc)
            await asyncio.sleep(1)


async def _handle_message(channel: str, payload: Dict[str, Any]) -> None:
    if payload.get('origin') == _worker_id:
        return

    if channel == WS_BROADCAST_CHANNEL:
        ws_channel = payload.get('channel')
        data = payload.get('data')
        if not ws_channel or data is None:
            return
        try:
            from wiregate.routes.core.websocket import ws_manager
            await ws_manager.broadcast_local(ws_channel, data)
        except Exception as exc:
            logger.debug("WS fanout forward failed: %s", exc)
        return

    if channel == CONFIG_INVALIDATE_CHANNEL:
        await _refresh_config_cache(payload.get('config_name'))


async def _refresh_config_cache(config_name: Optional[str]) -> None:
    import os
    from ..Config.DashboardConfig import DashboardConfig
    from .Configuration import Configuration
    from .Registry import Configurations, rebuild_configuration_indexes
    from .Bootstrap import InitWireguardConfigurationsList

    try:
        if config_name:
            wg_conf_path = DashboardConfig.GetConfig("Server", "wg_conf_path")[1]
            conf_file = os.path.join(wg_conf_path, f'{config_name}.conf')
            if os.path.isfile(conf_file):
                logger.info("Cross-worker config refresh: reloading %s", config_name)
                Configurations[config_name] = await Configuration.create_async(config_name)
            else:
                logger.info("Cross-worker config refresh: removing %s", config_name)
                Configurations.pop(config_name, None)
            rebuild_configuration_indexes()
        else:
            logger.info("Cross-worker config refresh: full reload")
            await InitWireguardConfigurationsList()
    except Exception as exc:
        logger.warning("Cross-worker config refresh failed: %s", exc)
