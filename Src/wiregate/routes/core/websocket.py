"""
WebSocket Real-Time Update endpoints.

Extracted from core_api.py: lines 2593-2997.
"""
import asyncio
import logging
import json
import time
from datetime import datetime
from typing import Dict, Any, List, Optional

from fastapi import WebSocket, WebSocketDisconnect, Cookie, APIRouter

from ...modules.Core import DashboardConfig, Configurations

from ._helpers import _get_system_status_data

logger = logging.getLogger('wiregate')

router = APIRouter()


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
        from ...modules.Config import SESSION_TIMEOUT
        from ...modules.App import SESSION_SECRET_KEY
        from ...modules.Security.Security import security_manager
        from itsdangerous import URLSafeTimedSerializer
        from cryptography.fernet import Fernet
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
        """Broadcast message to local connections and fan out to peer workers."""
        await self.broadcast_local(channel, data, exclude=exclude)
        try:
            from ...modules.CORE.WorkerCoordination import (
                is_coordination_enabled,
                publish_ws_broadcast,
            )
            if is_coordination_enabled():
                await publish_ws_broadcast(channel, data)
        except Exception as exc:
            logger.debug("Cross-worker WS broadcast skipped: %s", exc)

    async def broadcast_local(self, channel: str, data: dict, exclude: Optional[WebSocket] = None):
        """Broadcast message to connections on this worker only."""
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
    from ...modules.Security.Security import security_manager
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
            configs = await asyncio.gather(
                *[config.toJson() for config in list(Configurations.values())]
            )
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
                peers_json = await asyncio.gather(*[peer.toJson() for peer in peers])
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


# Export for use in App.py background tasks
def get_ws_manager() -> SecureWebSocketManager:
    """Get the global WebSocket manager instance"""
    return ws_manager
