"""
Cloudflare Zero Trust Tunnel Manager

Manages Cloudflare Tunnel(s) that front wg-tcp-tunnel servers, giving
WireGuard/AmneziaWG peers a public hostname when UDP is blocked.

Two management models (both remote-managed, ``config_src: "cloudflare"``):

* ``api``   — the dashboard provisions the tunnel through the Cloudflare API
  (POST /accounts/{account}/cfd_tunnel), fetches the tunnel token, adds
  ``tcp://127.0.0.1:<port>`` public hostnames, and runs ``cloudflared``.
  Requires an API token with Cloudflare Tunnel:Edit (account) + DNS:Edit
  (zone).
* ``token`` — the operator pre-provisions a remote-managed tunnel and only
  pastes the tunnel token (env ``CF_TUNNEL_TOKEN`` or the enable request).
  Hostname configuration still goes through the API when ``CF_API_TOKEN`` is
  present; otherwise the operator configures ingress in the Cloudflare
  dashboard (status-only mode).

Secrets policy (see plan "Security design"):

* The Cloudflare API token lives in ``.env`` (``CF_API_TOKEN``) or in the
  dashboard settings file, encrypted at rest with a Fernet key derived from
  ``CF_ENC_KEY``. It is never stored in the database and never returned by
  any endpoint.
* Tunnel tokens (bearer credentials for running a tunnel) are stored in the
  ``cloudflare_tunnels.token_enc`` column, Fernet-encrypted with the same
  key. ``cloudflared`` is spawned with the token via the ``TUNNEL_TOKEN``
  environment variable — never on argv (no /proc exposure).
* Log lines are passed through :func:`redact_secrets` so bearer material is
  masked even in debug logs.
"""

import asyncio
import base64
import hashlib
import json
import logging
import os
import re
import subprocess
import threading
from typing import Any, Dict, List, Optional

from cryptography.fernet import Fernet, InvalidToken

logger = logging.getLogger('wiregate')

CF_API_BASE = "https://api.cloudflare.com/client/v4"
DEFAULT_SHARED_TUNNEL_NAME = "wiregate"
_CLOUDFLARED_LOG_CAP_BYTES = 5 * 1024 * 1024


# ============================================================================
# Secret redaction
# ============================================================================

_JWT_RE = re.compile(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b")
_HEADER_RE = re.compile(r"(?i)\b(authorization|cf-access-token|proxy-authorization)\s*[:=][^\r\n]*")
_BEARER_RE = re.compile(r"(?i)\b(bearer|token|secret)\s+[A-Za-z0-9_\-\.]{12,}")


def redact_secrets(text: str) -> str:
    """Mask bearer material (JWT, Authorization/Cf-Access-Token headers,
    ``Bearer <token>`` sequences) so secrets never reach the logs."""
    if not text:
        return text
    out = _JWT_RE.sub("eyJ***REDACTED***", text)
    # Mask the whole header value (covers `Bearer <token>` and the raw JWT).
    out = _HEADER_RE.sub(lambda m: f"{m.group(1)}: ***REDACTED***", out)
    return _BEARER_RE.sub(lambda m: f"{m.group(1)} ***REDACTED***", out)


# ============================================================================
# At-rest encryption (Fernet key derived from CF_ENC_KEY)
# ============================================================================

_fernet_lock = threading.Lock()
_fernet_instance = None


def _get_fernet() -> Optional[Fernet]:
    """Build (and cache) a Fernet instance from CF_ENC_KEY.

    Returns None when CF_ENC_KEY is unset — callers then fall back to env-only
    secrets and refuse to persist anything.
    """
    global _fernet_instance
    if _fernet_instance is not None:
        return _fernet_instance
    with _fernet_lock:
        if _fernet_instance is not None:
            return _fernet_instance
        key = os.environ.get("CF_ENC_KEY", "")
        if not key:
            return None
        digest = hashlib.sha256(key.encode("utf-8")).digest()
        _fernet_instance = Fernet(base64.urlsafe_b64encode(digest))
        return _fernet_instance


def encrypt_secret(plaintext: str) -> Optional[str]:
    f = _get_fernet()
    if f is None or not plaintext:
        return None
    return f.encrypt(plaintext.encode("utf-8")).decode("ascii")


def decrypt_secret(ciphertext: Optional[str]) -> Optional[str]:
    f = _get_fernet()
    if f is None or not ciphertext:
        return None
    try:
        return f.decrypt(ciphertext.encode("ascii")).decode("utf-8")
    except InvalidToken:
        logger.error("Failed to decrypt a stored secret (CF_ENC_KEY changed?)")
        return None


# ============================================================================
# Settings file (dashboard-editable, encrypted API token)
# ============================================================================

def _settings_path() -> str:
    try:
        from ..Config.Settings import settings
        return os.path.join(settings.configuration_path, "db", "cloudflare_settings.json")
    except Exception:
        return os.path.join(os.path.expanduser("~"), ".wiregate", "cloudflare_settings.json")


def _load_settings_file() -> Dict[str, Any]:
    try:
        with open(_settings_path(), "r", encoding="utf-8") as fh:
            return json.load(fh)
    except Exception:
        return {}


def _save_settings_file(data: Dict[str, Any]) -> None:
    try:
        path = _settings_path()
        os.makedirs(os.path.dirname(path), exist_ok=True)
        tmp = f"{path}.tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            json.dump(data, fh)
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
    except Exception as e:
        logger.error(f"Failed to save Cloudflare settings: {e}")


def _resolve_api_token() -> Optional[str]:
    """API token from (1) dashboard settings file, (2) CF_API_TOKEN env."""
    data = _load_settings_file()
    enc = data.get("api_token_enc")
    if enc:
        token = decrypt_secret(enc)
        if token:
            return token
    return os.environ.get("CF_API_TOKEN", "") or None


def _resolve_account_id() -> Optional[str]:
    data = _load_settings_file()
    return data.get("account_id") or os.environ.get("CF_ACCOUNT_ID", "") or None


def _resolve_zone() -> Optional[str]:
    data = _load_settings_file()
    return data.get("zone") or os.environ.get("CF_ZONE_ID", "") or None


# ============================================================================
# Cloudflare API v4 client (httpx; never logs Authorization headers)
# ============================================================================

class CloudflareApiError(Exception):
    """Raised when the Cloudflare API rejects a request."""

    def __init__(self, message: str, status_code: Optional[int] = None,
                 cf_errors: Optional[List[Dict[str, Any]]] = None):
        super().__init__(message)
        self.status_code = status_code
        self.cf_errors = cf_errors or []


class CloudflareApiClient:
    """Minimal Cloudflare API v4 client used by the tunnel manager."""

    def __init__(self, api_token: str, account_id: Optional[str] = None):
        self.api_token = api_token
        self.account_id = account_id

    async def _request(self, method: str, path: str, payload: Optional[dict] = None,
                       timeout: float = 30.0) -> Dict[str, Any]:
        import httpx

        headers = {
            "Authorization": f"Bearer {self.api_token}",
            "Content-Type": "application/json",
        }
        url = f"{CF_API_BASE}{path}"
        try:
            async with httpx.AsyncClient(timeout=timeout) as client:
                resp = await client.request(method, url, headers=headers, json=payload)
        except Exception as e:
            raise CloudflareApiError(f"Cloudflare API request failed: {redact_secrets(str(e))}")

        try:
            body = resp.json()
        except Exception:
            raise CloudflareApiError(
                f"Cloudflare API returned non-JSON response (HTTP {resp.status_code})",
                status_code=resp.status_code,
            )

        if resp.status_code >= 400 or body.get("success") is False:
            errors = body.get("errors", [])
            detail = "; ".join(
                f"{e.get('code')}: {redact_secrets(str(e.get('message', '')))}" for e in errors
            ) or f"HTTP {resp.status_code}"
            raise CloudflareApiError(
                f"Cloudflare API {method} {path} failed: {detail}",
                status_code=resp.status_code,
                cf_errors=errors,
            )
        return body

    async def verify_token(self) -> Dict[str, Any]:
        """GET /user/tokens/verify — check the API token and its scope."""
        body = await self._request("GET", "/user/tokens/verify")
        result = body.get("result", {})
        return {
            "id": result.get("id"),
            "status": result.get("status"),
            "scopes": [s.get("permissions", {}) for s in result.get("policies", [])],
        }

    async def list_tunnels(self) -> List[Dict[str, Any]]:
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        body = await self._request("GET", f"/accounts/{self.account_id}/cfd_tunnel?per_page=100")
        return body.get("result", [])

    async def find_tunnel(self, name: str) -> Optional[Dict[str, Any]]:
        for tunnel in await self.list_tunnels():
            if tunnel.get("name") == name and not tunnel.get("deleted"):
                return tunnel
        return None

    async def create_tunnel(self, name: str) -> Dict[str, Any]:
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        body = await self._request(
            "POST",
            f"/accounts/{self.account_id}/cfd_tunnel",
            payload={"name": name, "config_src": "cloudflare", "tun_type": "cfd_tunnel"},
        )
        return body.get("result", {})

    async def get_tunnel_token(self, tunnel_id: str) -> Optional[str]:
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        body = await self._request("GET", f"/accounts/{self.account_id}/cfd_tunnel/{tunnel_id}/token")
        return body.get("result", None)

    async def get_tunnel_config(self, tunnel_id: str) -> Dict[str, Any]:
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        body = await self._request(
            "GET", f"/accounts/{self.account_id}/cfd_tunnel/{tunnel_id}/configurations"
        )
        return body.get("result", {})

    async def set_tunnel_config(self, tunnel_id: str, ingress: List[Dict[str, str]]) -> bool:
        """PUT the full ingress list for a remote-managed tunnel.

        With DNS:Edit the API also creates/updates the CNAME records for the
        public hostnames. Passing an empty ingress list removes all public
        hostnames from the tunnel.
        """
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        await self._request(
            "PUT",
            f"/accounts/{self.account_id}/cfd_tunnel/{tunnel_id}/configurations",
            payload={"config": {"ingress": ingress, "warp_routing": {"enabled": False}}},
        )
        return True

    async def delete_tunnel(self, tunnel_id: str) -> bool:
        if not self.account_id:
            raise CloudflareApiError("CF_ACCOUNT_ID is not configured")
        await self._request("DELETE", f"/accounts/{self.account_id}/cfd_tunnel/{tunnel_id}")
        return True


# ============================================================================
# cloudflared process management (token via TUNNEL_TOKEN env, never argv)
# ============================================================================

def _find_cloudflared() -> str:
    paths = [
        "/WireGate/cloudflared",
        "/usr/local/bin/cloudflared",
        "/usr/bin/cloudflared",
        "cloudflared",
    ]
    for path in paths:
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return "cloudflared"


def _last_log_lines(path: str, n: int = 25) -> List[str]:
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            return fh.read().splitlines()[-n:]
    except Exception:
        return []


class CloudflaredProcess:
    """Runs `cloudflared tunnel run` for a remote-managed tunnel."""

    def __init__(self, token: str, log_path: str, binary: Optional[str] = None):
        self.token = token
        self.log_path = log_path
        self.binary = binary or _find_cloudflared()
        self.process: Optional[subprocess.Popen] = None
        self._lock = threading.Lock()

    @property
    def is_running(self) -> bool:
        with self._lock:
            return self.process is not None and self.process.poll() is None

    def start(self) -> Dict[str, Any]:
        with self._lock:
            return self._start_internal()

    def _start_internal(self) -> Dict[str, Any]:
        if self.process is not None and self.process.poll() is None:
            return {'success': False, 'error': 'cloudflared is already running'}
        try:
            os.makedirs(os.path.dirname(self.log_path), exist_ok=True)
            self._rotate_log_if_large()
            log_fh = open(self.log_path, "a", encoding="utf-8")
            env = os.environ.copy()
            env["TUNNEL_TOKEN"] = self.token
            self.process = subprocess.Popen(
                [self.binary, "--no-autoupdate", "tunnel", "run"],
                stdout=log_fh,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                env=env,
                start_new_session=True,
            )
            logger.info(f"cloudflared started with PID {self.process.pid} (token via env)")
            return {'success': True, 'pid': self.process.pid}
        except FileNotFoundError:
            msg = "cloudflared binary not found"
            logger.error(msg)
            return {'success': False, 'error': msg}
        except Exception as e:
            msg = f"Failed to start cloudflared: {e}"
            logger.error(msg)
            return {'success': False, 'error': msg}

    def _rotate_log_if_large(self) -> None:
        """Keep cloudflared.log bounded: rotate to `.1` when it exceeds the cap."""
        try:
            if os.path.getsize(self.log_path) > _CLOUDFLARED_LOG_CAP_BYTES:
                os.replace(self.log_path, f"{self.log_path}.1")
        except FileNotFoundError:
            pass
        except OSError as e:
            logger.warning(f"Could not rotate cloudflared log: {e}")

    def stop(self) -> Dict[str, Any]:
        with self._lock:
            if self.process is None:
                return {'success': True, 'message': 'cloudflared is not running'}
            if self.process.poll() is not None:
                self.process = None
                return {'success': True, 'message': 'cloudflared has already stopped'}
            try:
                pid = self.process.pid
                logger.info(f"Stopping cloudflared (PID {pid})")
                self.process.terminate()
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(timeout=2)
                self.process = None
                return {'success': True, 'pid': pid}
            except Exception as e:
                msg = f"Failed to stop cloudflared: {e}"
                logger.error(msg)
                return {'success': False, 'error': msg}

    def get_status(self) -> Dict[str, Any]:
        running = self.is_running
        status = {
            'running': running,
            'pid': self.process.pid if running else None,
            'binary': self.binary,
            'log_path': self.log_path,
        }
        if running:
            last = _last_log_lines(self.log_path)
            # cloudflared logs its established edge connection count; surface
            # the most recent lines (redacted) for diagnostics.
            status['last_log'] = [redact_secrets(line) for line in last]
        return status


# ============================================================================
# Manager
# ============================================================================

def sanitize_hostname_label(name: str) -> str:
    """Lowercase label safe for a DNS hostname (used for default hostnames)."""
    out = re.sub(r"[^a-z0-9-]", "-", name.lower())
    out = re.sub(r"-+", "-", out).strip("-")
    return out or "wg"


class CloudflareTunnelManager:
    """Singleton manager for Cloudflare tunnels fronting wg-tcp-tunnel."""

    _instance = None
    _lock = threading.Lock()

    def __new__(cls):
        with cls._lock:
            if cls._instance is None:
                cls._instance = super().__new__(cls)
                cls._instance._initialized = False
            return cls._instance

    def __init__(self):
        if self._initialized:
            return
        self._routes: Dict[str, Dict[str, Any]] = {}  # config_name -> db row
        self._cloudflared: Optional[CloudflaredProcess] = None
        self._cloudflared_lock = threading.Lock()
        self._api: Optional[CloudflareApiClient] = None
        self._db = None
        self._initialized = True
        logger.info("CloudflareTunnelManager initialized")

    # ------------------------------------------------------------------
    # DB helpers (mirrors WgTcpTunnelManager)
    # ------------------------------------------------------------------

    def _get_db(self):
        if self._db is None:
            try:
                from ..DataBase.Accessors import get_db
                self._db = self._run_async(get_db())
            except ImportError:
                logger.warning("Could not import database manager")
        return self._db

    def _run_async(self, coro):
        try:
            loop = asyncio.get_event_loop()
            if loop.is_running():
                import concurrent.futures
                with concurrent.futures.ThreadPoolExecutor() as pool:
                    future = pool.submit(asyncio.run, coro)
                    return future.result(timeout=10)
            else:
                return loop.run_until_complete(coro)
        except RuntimeError:
            return asyncio.run(coro)

    def _get_api(self) -> Optional[CloudflareApiClient]:
        token = _resolve_api_token()
        if not token:
            return None
        if self._api is None:
            self._api = CloudflareApiClient(token, _resolve_account_id())
        return self._api

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    async def load_tunnels(self):
        """Load persisted cloudflare tunnel routes and reconcile state.

        Must be called from the uvicorn event loop (mirrors
        WgTcpTunnelManager.load_routes) so asyncpg connections stay on their
        owning loop. Re-spawns cloudflared when routes carry a token.
        """
        try:
            from ..DataBase.Accessors import get_db
            db = await get_db()
            if db is None:
                return
            if not hasattr(db, 'get_all_cloudflare_tunnels'):
                return
            method = db.get_all_cloudflare_tunnels
            import inspect
            routes = await method() if inspect.iscoroutinefunction(method) else method()

            self._routes = {}
            for row in routes:
                self._routes[row['config_name']] = row
            logger.info(f"Loaded {len(self._routes)} Cloudflare tunnel route(s)")

            # Heal drift: CF-exposed wg-tcp-tunnel servers must bind loopback
            # (raw TCP port not publicly reachable), and each tunnel's ingress
            # must match the local route table.
            for row in self._routes.values():
                self._ensure_loopback_bind(row['config_name'])
            api = self._get_api()
            if api is not None:
                for tunnel_id in {
                        r.get('tunnel_id') for r in self._routes.values()
                        if r.get('tunnel_id')}:
                    try:
                        await self._sync_tunnel_config(api, tunnel_id)
                    except CloudflareApiError as e:
                        logger.warning(
                            f"Startup Cloudflare ingress sync failed for tunnel "
                            f"{tunnel_id}: {e}")

            token = self._active_tunnel_token()
            if token and self._routes:
                self._ensure_cloudflared(token)
            elif self._cloudflared is not None and self._cloudflared.is_running:
                logger.info("No Cloudflare routes configured, stopping cloudflared")
                self._cloudflared.stop()
        except Exception as e:
            logger.error(f"Failed to load Cloudflare tunnel routes: {e}")

    def _active_tunnel_token(self) -> Optional[str]:
        """Tunnel token from env (token-only model) or stored routes."""
        env_token = os.environ.get("CF_TUNNEL_TOKEN", "")
        if env_token:
            return env_token
        for row in self._routes.values():
            token = decrypt_secret(row.get("token_enc"))
            if token:
                return token
        return None

    def _ensure_cloudflared(self, token: str) -> Dict[str, Any]:
        with self._cloudflared_lock:
            if self._cloudflared is None:
                from ..Config.Settings import settings
                log_path = os.path.join(settings.configuration_path, "db", "cloudflared.log")
                self._cloudflared = CloudflaredProcess(token, log_path)
            if self._cloudflared.is_running:
                return {'success': True, 'message': 'cloudflared already running'}
            return self._cloudflared.start()

    def _ensure_loopback_bind(self, config_name: str) -> None:
        """CF-exposed wg-tcp-tunnel servers must bind 127.0.0.1 so the raw TCP
        port is not publicly reachable — only via the Cloudflare carrier."""
        try:
            from ..Utilities.WgTcpTunnelManager import get_wgtcptunnel_manager
            wg = get_wgtcptunnel_manager()
            server = wg.get_server(config_name)
            if server is None or getattr(server, 'bind_address', '0.0.0.0') == '127.0.0.1':
                return
            route = wg.get_route(config_name)
            if route is None:
                return
            if getattr(server, 'routing_enabled', False):
                logger.warning(
                    "Rebinding shared wg-tcp-tunnel server on port %s to 127.0.0.1 "
                    "because %s is Cloudflare-fronted — other configs sharing the "
                    "port are no longer directly reachable",
                    server.tcp_port, config_name,
                )
            wg.enable(config_name, route.tcp_port, route.wireguard_port,
                      bind_address='127.0.0.1')
            logger.info(f"Rebound wg-tcp-tunnel server for {config_name} to "
                        "127.0.0.1 (Cloudflare-fronted)")
        except Exception as e:
            logger.warning(f"Failed to enforce loopback bind for Cloudflare "
                           f"route {config_name}: {e}")

    async def enable(self, config_name: str, hostname: Optional[str] = None,
                     zone: Optional[str] = None, service_port: int = None,
                     managed: str = 'api', tunnel_name: Optional[str] = None,
                     tunnel_token: Optional[str] = None,
                     service_token_id: Optional[str] = None) -> Dict[str, Any]:
        """Expose a wg-tcp-tunnel route through a Cloudflare tunnel.

        Order: ensure tunnel (api mode) -> persist row (encrypted token) ->
        sync tunnel ingress -> run cloudflared.
        """
        try:
            if service_port is None:
                return {'success': False, 'error': 'service_port (wg-tcp-tunnel TCP port) is required'}

            api = self._get_api()
            resolved_zone = zone or _resolve_zone()
            resolved_hostname = hostname
            if not resolved_hostname and resolved_zone:
                resolved_hostname = f"{sanitize_hostname_label(config_name)}.{resolved_zone}"
            if not resolved_hostname:
                return {'success': False, 'error': 'hostname or zone is required to expose the tunnel'}

            tunnel_id = None
            tunnel_token = tunnel_token or os.environ.get("CF_TUNNEL_TOKEN", "") or None

            if managed == 'api':
                if api is None:
                    return {'success': False,
                            'error': 'API-managed mode requires CF_API_TOKEN (and CF_ACCOUNT_ID) — '
                                     'or use managed=token with CF_TUNNEL_TOKEN'}
                # Reuse a shared tunnel per instance by default so one
                # cloudflared process fronts every config.
                name = tunnel_name or DEFAULT_SHARED_TUNNEL_NAME
                tunnel = await api.find_tunnel(name)
                if tunnel is None:
                    tunnel = await api.create_tunnel(name)
                    logger.info(f"Created Cloudflare tunnel {name}: {tunnel.get('id')}")
                tunnel_id = tunnel.get('id')
                if not tunnel_id:
                    return {'success': False, 'error': 'Cloudflare API did not return a tunnel id'}
                fetched = await api.get_tunnel_token(tunnel_id)
                if fetched:
                    tunnel_token = fetched
            else:
                if not tunnel_token:
                    return {'success': False,
                            'error': 'token-managed mode requires a tunnel token '
                                     '(CF_TUNNEL_TOKEN or tunnel_token)'}
                # Attach hostnames through the API when credentials exist: look
                # up the operator's pre-provisioned tunnel by name so ingress
                # can be synced. Without a match (or API token) the operator
                # configures ingress in the Cloudflare dashboard (status-only).
                if api is not None and not tunnel_id:
                    try:
                        found = await api.find_tunnel(tunnel_name or DEFAULT_SHARED_TUNNEL_NAME)
                        if found:
                            tunnel_id = found.get('id')
                    except CloudflareApiError as e:
                        logger.warning(f"Could not look up token-managed tunnel: {e}")

            token_enc = encrypt_secret(tunnel_token) if tunnel_token else None
            if tunnel_token and not token_enc:
                logger.warning(
                    "Tunnel token for %s could not be encrypted at rest "
                    "(CF_ENC_KEY not set) — cloudflared will not be re-spawned "
                    "after a restart until the token is provided again via "
                    "CF_TUNNEL_TOKEN or the enable request", config_name)
            row = {
                'config_name': config_name,
                'tunnel_id': tunnel_id,
                'tunnel_name': tunnel_name,
                'zone': resolved_zone,
                'hostname': resolved_hostname,
                'service_port': service_port,
                'token_enc': token_enc,
                'managed': managed,
                'service_token_id': service_token_id,
                'status': 'pending',
            }
            self._routes[config_name] = row
            await self._save_route(row)
            self._routes[config_name] = dict(row)

            # Sync tunnel ingress through the API when possible. In token-only
            # status mode (no API token) the operator configures the hostname
            # in the Cloudflare dashboard.
            if api is not None and tunnel_id:
                try:
                    await self._sync_tunnel_config(api, tunnel_id)
                except CloudflareApiError as e:
                    logger.warning(f"Cloudflare hostname sync failed: {e}")

            if tunnel_token:
                result = self._ensure_cloudflared(tunnel_token)
                if not result.get('success'):
                    logger.warning(f"cloudflared not running: {result.get('error')}")

            # The raw TCP port behind the tunnel must not be publicly bound.
            self._ensure_loopback_bind(config_name)

            row['status'] = 'enabled'
            await self._save_route(row)
            return {'success': True, 'hostname': resolved_hostname, 'tunnel_id': tunnel_id,
                    'managed': managed}
        except CloudflareApiError as e:
            logger.error(f"Cloudflare API error enabling {config_name}: {e}")
            return {'success': False, 'error': str(e)}
        except Exception as e:
            logger.error(f"Failed to enable Cloudflare tunnel for {config_name}: {e}")
            return {'success': False, 'error': str(e)}

    async def _sync_tunnel_config(self, api: CloudflareApiClient, tunnel_id: str) -> None:
        """Rewrite the tunnel's full ingress list from the routes table."""
        ingress = []
        for row in self._routes.values():
            if row.get('tunnel_id') == tunnel_id:
                port = row.get('service_port')
                if port:
                    ingress.append({
                        "hostname": row['hostname'],
                        "service": f"tcp://127.0.0.1:{int(port)}",
                    })
        logger.info(f"Syncing Cloudflare tunnel {tunnel_id} ingress: {len(ingress)} hostname(s)")
        await api.set_tunnel_config(tunnel_id, ingress)

    async def _save_route(self, row: Dict[str, Any]) -> bool:
        try:
            db = self._get_db()
            if db is None or not hasattr(db, 'save_cloudflare_tunnel'):
                return False
            method = db.save_cloudflare_tunnel
            import inspect
            args = (
                row['config_name'], row.get('tunnel_id'), row.get('tunnel_name'),
                row.get('zone'), row.get('hostname'), row.get('service_port'),
                row.get('token_enc'), row.get('managed', 'api'),
                row.get('service_token_id'), row.get('status', 'pending'),
            )
            if inspect.iscoroutinefunction(method):
                return await method(*args)
            return method(*args)
        except Exception as e:
            logger.error(f"Failed to save Cloudflare tunnel route: {e}")
            return False

    async def _delete_route(self, config_name: str) -> bool:
        try:
            db = self._get_db()
            if db is None or not hasattr(db, 'delete_cloudflare_tunnel'):
                return False
            method = db.delete_cloudflare_tunnel
            import inspect
            if inspect.iscoroutinefunction(method):
                return await method(config_name)
            return method(config_name)
        except Exception as e:
            logger.error(f"Failed to delete Cloudflare tunnel route: {e}")
            return False

    async def disable(self, config_name: str) -> Dict[str, Any]:
        """Remove the Cloudflare hostname for a config and stop cloudflared
        when no routes remain."""
        try:
            row = self._routes.pop(config_name, None)
            if row is None:
                return {'success': True, 'message': 'No Cloudflare route configured'}

            api = self._get_api()
            tunnel_id = row.get('tunnel_id')
            if api is not None and tunnel_id:
                try:
                    await self._sync_tunnel_config(api, tunnel_id)
                except CloudflareApiError as e:
                    logger.warning(f"Cloudflare hostname removal failed: {e}")

            await self._delete_route(config_name)

            if not self._routes:
                if self._cloudflared is not None and self._cloudflared.is_running:
                    self._cloudflared.stop()
            else:
                token = self._active_tunnel_token()
                if token:
                    self._ensure_cloudflared(token)

            return {'success': True, 'message': f"Cloudflare tunnel disabled for {config_name}"}
        except Exception as e:
            logger.error(f"Failed to disable Cloudflare tunnel for {config_name}: {e}")
            return {'success': False, 'error': str(e)}

    def get_routes(self) -> List[Dict[str, Any]]:
        """All routes without any secret material."""
        routes = []
        for row in self._routes.values():
            routes.append({
                'config_name': row.get('config_name'),
                'tunnel_id': row.get('tunnel_id'),
                'tunnel_name': row.get('tunnel_name'),
                'zone': row.get('zone'),
                'hostname': row.get('hostname'),
                'service_port': row.get('service_port'),
                'managed': row.get('managed', 'api'),
                'service_token_id': row.get('service_token_id'),
                'status': row.get('status', 'pending'),
            })
        return routes

    def get_route(self, config_name: str) -> Optional[Dict[str, Any]]:
        """Route for Peer.py config emission (no secret material)."""
        row = self._routes.get(config_name)
        if not row:
            return None
        return {
            'hostname': row.get('hostname'),
            'service_port': row.get('service_port'),
            'managed': row.get('managed', 'api'),
            'service_token_id': row.get('service_token_id'),
        }

    def get_status(self) -> Dict[str, Any]:
        cf_status = self._cloudflared.get_status() if self._cloudflared is not None else {
            'running': False,
            'pid': None,
            'binary': None,
        }
        return {
            'routes': self.get_routes(),
            'route_count': len(self._routes),
            'cloudflared': cf_status,
            'api_configured': self._get_api() is not None,
            'account_id': _resolve_account_id(),
            'zone': _resolve_zone(),
        }

    def stop_all(self) -> Dict[str, Any]:
        if self._cloudflared is not None:
            return self._cloudflared.stop()
        return {'success': True, 'message': 'cloudflared is not running'}


# ============================================================================
# Convenience functions
# ============================================================================

_manager: Optional[CloudflareTunnelManager] = None


def get_cloudflare_manager() -> CloudflareTunnelManager:
    global _manager
    if _manager is None:
        _manager = CloudflareTunnelManager()
    return _manager


async def enable_cloudflare_tunnel(config_name: str, hostname: str = None,
                                   zone: str = None, service_port: int = None,
                                   managed: str = 'api', tunnel_name: str = None,
                                   tunnel_token: str = None,
                                   service_token_id: str = None) -> Dict[str, Any]:
    return await get_cloudflare_manager().enable(
        config_name, hostname=hostname, zone=zone, service_port=service_port,
        managed=managed, tunnel_name=tunnel_name, tunnel_token=tunnel_token,
        service_token_id=service_token_id,
    )


async def disable_cloudflare_tunnel(config_name: str) -> Dict[str, Any]:
    return await get_cloudflare_manager().disable(config_name)


def get_cloudflare_status() -> Dict[str, Any]:
    return get_cloudflare_manager().get_status()


def get_cloudflare_routes() -> List[Dict[str, Any]]:
    return get_cloudflare_manager().get_routes()
