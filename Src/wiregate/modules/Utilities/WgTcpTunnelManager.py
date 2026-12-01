"""
WgTcpTunnel Server Manager

Manages wg-tcp-tunnel server processes for UDP-over-TCP tunneling support.
The server wraps WireGuard UDP traffic in TCP for use in networks where UDP is blocked.

This is a simpler alternative to UdpTlsPipe that doesn't require TLS certificates.
It uses the wg-tcp-tunnel binary which implements the same protocol as the client.

Supports two modes:
1. Single destination mode: One TCP port to one UDP port (legacy)
2. Shared/routing mode: One TCP port to multiple UDP ports (multiple configs share a TCP port)
   - Clients send 2-byte big-endian UDP port identifier at connection start
   - Server routes connections to the appropriate UDP port

Binary usage:
  # Single destination:
  wg-tcp-tunnel --src-tcp=0.0.0.0:PORT --dst-udp=127.0.0.1:51820
  
  # Multiple destinations (routing mode):
  wg-tcp-tunnel -T 0.0.0.0:443 -u 127.0.0.1:51820 -u 127.0.0.1:51821
"""

import subprocess
import os
import logging
import threading
import ipaddress
import re
import shutil
from typing import Dict, Optional, Any, List, Tuple
from dataclasses import dataclass
from datetime import datetime, timedelta

from .SSLConfig import (
    WGTCPTUNNEL_CERTS_DIR,
    SSL_LOCATIONS,
    SSL_CERT_FILENAME,
    SSL_KEY_FILENAME,
)
from ..Config.SSLCertManager import get_ssl_certificates
from ..Security.Validation import resolve_under, validate_filename

logger = logging.getLogger('wiregate')

# Directory to store auto-generated certificates (from SSLConfig for consistency)
CERTS_DIR = WGTCPTUNNEL_CERTS_DIR

_WG_TCP_TUNNEL_BINARIES = (
    '/WireGate/wg-tcp-tunnel',
    '/usr/local/bin/wg-tcp-tunnel',
    '/usr/bin/wg-tcp-tunnel',
)
_CPU_AFFINITY_RE = re.compile(r'^\d+(?:,\d+)*$')

# Constant allowlist of TLS filenames. Returning paths built only from these
# constants (never the raw user string) keeps CodeQL from treating sinks as
# tainted after validation.
_ALLOWED_TLS_FILENAMES = frozenset({
    SSL_CERT_FILENAME,
    SSL_KEY_FILENAME,
    'ca.pem',
    'fullchain.pem',
    'privkey.pem',
    'chain.pem',
})


def _tls_path_allowlist() -> Tuple[str, ...]:
    """Build absolute TLS paths exclusively from constant bases + filenames."""
    paths: List[str] = []
    for base in (CERTS_DIR, *SSL_LOCATIONS):
        for name in _ALLOWED_TLS_FILENAMES:
            try:
                paths.append(resolve_under(str(base), name))
            except ValueError:
                continue
    return tuple(paths)


def _resolve_tls_path(path: str) -> str:
    """Map an admin-supplied TLS path onto a constant allowlisted path.

    Returns a string drawn from ``_tls_path_allowlist()`` (untainted source),
    never the original user-provided path string.
    """
    if not path:
        raise ValueError("Invalid TLS path")

    name = os.path.basename(str(path).replace('\\', '/'))
    if name not in _ALLOWED_TLS_FILENAMES:
        raise ValueError("TLS filename not in allowlist")

    allowlist = _tls_path_allowlist()
    try:
        want = os.path.realpath(path)
    except OSError:
        want = None

    for safe in allowlist:
        if os.path.basename(safe) != name:
            continue
        if want is not None:
            try:
                if os.path.realpath(safe) == want:
                    return safe
            except OSError:
                continue
        else:
            return safe

    # Relative / not-yet-created: return the CERTS_DIR entry for this filename.
    for safe in allowlist:
        if os.path.basename(safe) == name and str(safe).startswith(str(CERTS_DIR)):
            return safe
    for safe in allowlist:
        if os.path.basename(safe) == name:
            return safe
    raise ValueError("TLS path outside allowed directories")


def _validated_listen_port(port: int, label: str) -> int:
    if not isinstance(port, int) or not (1 <= port <= 65535):
        raise ValueError(f"Invalid {label}: {port}")
    return port


def _validated_bind_address(bind_address: str) -> str:
    try:
        return str(ipaddress.ip_address(bind_address))
    except ValueError as exc:
        raise ValueError(f"Invalid bind address: {bind_address}") from exc


def _resolve_wg_tcp_tunnel_binary() -> str:
    for path in _WG_TCP_TUNNEL_BINARIES:
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    resolved = shutil.which('wg-tcp-tunnel')
    if resolved and os.path.isfile(resolved) and os.access(resolved, os.X_OK):
        return resolved
    raise FileNotFoundError("wg-tcp-tunnel binary not found")


def generate_self_signed_cert(config_name: str) -> Tuple[str, str]:
    """
    Generate a self-signed certificate and key for the given config.
    Returns tuple of (cert_path, key_path).
    """
    try:
        from cryptography import x509
        from cryptography.x509.oid import NameOID
        from cryptography.hazmat.primitives import hashes
        from cryptography.hazmat.backends import default_backend
        from cryptography.hazmat.primitives.asymmetric import rsa
        from cryptography.hazmat.primitives import serialization
    except ImportError:
        logger.error("cryptography library not installed. Run: pip install cryptography")
        raise ImportError("cryptography library required for self-signed certificate generation")
    
    cert_key = f"{config_name}.crt"
    key_key = f"{config_name}.key"
    is_valid, err = validate_filename(cert_key)
    if not is_valid:
        raise ValueError(f"Invalid config name for certificate: {err}")

    # Ensure certs directory exists
    CERTS_DIR.mkdir(parents=True, exist_ok=True)

    cert_path_s = resolve_under(str(CERTS_DIR), cert_key)
    key_path_s = resolve_under(str(CERTS_DIR), key_key)

    # Check if certs already exist and are still valid
    if os.path.isfile(cert_path_s) and os.path.isfile(key_path_s):
        try:
            with open(cert_path_s, 'rb') as f:
                existing_cert = x509.load_pem_x509_certificate(f.read(), default_backend())
            # Check if cert expires in more than 30 days
            if existing_cert.not_valid_after_utc > datetime.utcnow() + timedelta(days=30):
                logger.info(f"Using existing self-signed certificate for {config_name}")
                return cert_path_s, key_path_s
        except Exception as e:
            logger.warning(f"Existing certificate invalid, regenerating: {e}")
    
    logger.info(f"Generating self-signed certificate for {config_name}")
    
    # Generate private key
    key = rsa.generate_private_key(
        public_exponent=65537,
        key_size=2048,
        backend=default_backend()
    )
    
    # Generate certificate
    subject = issuer = x509.Name([
        x509.NameAttribute(NameOID.COUNTRY_NAME, "US"),
        x509.NameAttribute(NameOID.STATE_OR_PROVINCE_NAME, "California"),
        x509.NameAttribute(NameOID.LOCALITY_NAME, "San Francisco"),
        x509.NameAttribute(NameOID.ORGANIZATION_NAME, "WireGate"),
        x509.NameAttribute(NameOID.COMMON_NAME, f"wgtcptunnel-{config_name}"),
    ])
    
    cert = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(datetime.utcnow())
        .not_valid_after(datetime.utcnow() + timedelta(days=365))
        .add_extension(
            x509.SubjectAlternativeName([
                x509.DNSName("localhost"),
                x509.DNSName("*.local"),
                x509.IPAddress(ipaddress.IPv4Address("127.0.0.1")),
                x509.IPAddress(ipaddress.IPv4Address("0.0.0.0")),
            ]),
            critical=False,
        )
        .sign(key, hashes.SHA256(), default_backend())
    )
    
    # Write key to file
    with open(key_path_s, 'wb') as f:
        f.write(key.private_bytes(
            encoding=serialization.Encoding.PEM,
            format=serialization.PrivateFormat.TraditionalOpenSSL,
            encryption_algorithm=serialization.NoEncryption()
        ))
    os.chmod(key_path_s, 0o600)  # Secure the private key

    # Write certificate to file
    with open(cert_path_s, 'wb') as f:
        f.write(cert.public_bytes(serialization.Encoding.PEM))

    logger.info(f"Generated self-signed certificate: {cert_path_s}")
    return cert_path_s, key_path_s


@dataclass
class WgTcpTunnelRoute:
    """A route mapping a TCP port to a WireGuard UDP port"""
    config_name: str
    tcp_port: int
    wireguard_port: int
    
    @property
    def destination(self) -> str:
        return f"127.0.0.1:{self.wireguard_port}"


class WgTcpTunnelServer:
    """
    Manages a wg-tcp-tunnel server process that forwards TCP traffic to WireGuard UDP port(s).
    
    Supports two modes:
    1. Single destination mode: One TCP port to one UDP port (legacy)
    2. Shared/routing mode: One TCP port to multiple UDP ports
       - Clients send 2-byte big-endian UDP port identifier at connection start
       - Server routes connections to the appropriate UDP port
    
    Environment variables supported:
        MAX_CONNECTIONS: Maximum concurrent TCP connections per UDP source (default: 100)
        MAX_QUEUE_SIZE: Maximum queue size per connection (default: 1000)
        WG_TCP_TUNNEL_THREADS: Number of worker threads (default: auto-detect CPU count)
        WG_TCP_TUNNEL_CPU_AFFINITY: Comma-separated CPU list for thread affinity (Linux only, optional)
    """
    
    # Default configuration values
    DEFAULT_MAX_CONNECTIONS = 100
    DEFAULT_MAX_QUEUE_SIZE = 1000
    
    def __init__(self, tcp_port: int, wireguard_port: int = 51820,
                 max_connections: Optional[int] = None, max_queue_size: Optional[int] = None,
                 use_websocket: bool = False,
                 use_tls: bool = False, tls_cert_path: Optional[str] = None,
                 tls_key_path: Optional[str] = None, tls_ca_path: Optional[str] = None,
                 config_name: Optional[str] = None,
                 udp_ports: Optional[List[int]] = None,
                 thread_count: Optional[int] = None,
                 cpu_affinity: Optional[str] = None,
                 bind_address: str = "0.0.0.0"):
        """
        Initialize a wg-tcp-tunnel server.
        
        Args:
            tcp_port: TCP port to listen on
            wireguard_port: Single UDP port destination (legacy mode, ignored if udp_ports set)
            udp_ports: List of UDP ports for routing mode (multiple destinations)
            max_connections: Maximum concurrent TCP connections per UDP source
            max_queue_size: Maximum queue size per connection
            use_websocket: Enable WebSocket transport mode
            use_tls: Enable TLS encryption
            tls_cert_path: Path to TLS certificate file
            tls_key_path: Path to TLS private key file
            tls_ca_path: Path to CA certificate file for client verification
            config_name: Configuration name for logging
            thread_count: Number of worker threads (default: auto-detect CPU count)
            cpu_affinity: Comma-separated CPU list for thread affinity (Linux only, optional)
            bind_address: Address to bind the TCP listener to. Use 127.0.0.1 when
                the server is fronted by a Cloudflare tunnel so the raw TCP port
                is only reachable through the Cloudflare carrier.
        """
        self.tcp_port = tcp_port
        self.wireguard_port = wireguard_port
        self.max_connections = max_connections
        self.max_queue_size = max_queue_size
        self.use_websocket = use_websocket
        self.config_name = config_name or f"port_{tcp_port}"
        self.bind_address = bind_address
        # TLS configuration
        self.use_tls = use_tls
        self.tls_cert_path = tls_cert_path
        self.tls_key_path = tls_key_path
        self.tls_ca_path = tls_ca_path
        self._auto_generated_cert = False  # Track if we auto-generated certs
        # Multithreading configuration
        self.thread_count = thread_count
        self.cpu_affinity = cpu_affinity
        self.process: Optional[subprocess.Popen] = None
        self._lock = threading.Lock()
        
        # Routing mode: multiple UDP destinations
        # If udp_ports is set and has more than 1 port, use routing mode
        self.udp_ports: List[int] = udp_ports or [wireguard_port]
        self.routing_enabled = len(self.udp_ports) > 1
    
    @property
    def is_running(self) -> bool:
        """Check if the server process is running"""
        with self._lock:
            if self.process is None:
                return False
            return self.process.poll() is None
    
    def start(self) -> Dict[str, Any]:
        """Start the wg-tcp-tunnel server"""
        with self._lock:
            return self._start_internal()
    
    def stop(self) -> Dict[str, Any]:
        """Stop the wg-tcp-tunnel server"""
        with self._lock:
            return self._stop_internal()
    
    def get_status(self) -> Dict[str, Any]:
        """Get the status of the server"""
        with self._lock:
            running = self.process is not None and self.process.poll() is None
            return {
                'running': running,
                'tcp_port': self.tcp_port,
                'wireguard_port': self.wireguard_port,
                'udp_ports': self.udp_ports,
                'routing_enabled': self.routing_enabled,
                'max_connections': self.max_connections or self.DEFAULT_MAX_CONNECTIONS,
                'max_queue_size': self.max_queue_size or self.DEFAULT_MAX_QUEUE_SIZE,
                'use_websocket': self.use_websocket,
                'use_tls': self.use_tls,
                'tls_cert_path': self.tls_cert_path,
                'tls_key_path': self.tls_key_path,
                'tls_ca_path': self.tls_ca_path,
                'bind_address': self.bind_address,
                'pid': self.process.pid if running else None
            }
    
    def update_udp_ports(self, udp_ports: List[int],
                         bind_address: Optional[str] = None) -> Dict[str, Any]:
        """
        Update the UDP ports and restart the server if running.
        Used when adding/removing configs that share this TCP port.

        ``bind_address`` (optional) re-binds the listener. Loopback wins: if
        either the current or the new address is 127.0.0.1 (a Cloudflare-fronted
        config shares the port), the port stays loopback-only so the raw TCP
        port is never widened to public exposure.
        """
        with self._lock:
            was_running = self.process is not None and self.process.poll() is None
            
            # Stop if running
            if was_running:
                self._stop_internal()
            
            # Update ports
            self.udp_ports = udp_ports
            self.routing_enabled = len(self.udp_ports) > 1
            if len(self.udp_ports) == 1:
                self.wireguard_port = self.udp_ports[0]

            if bind_address is not None and bind_address != self.bind_address:
                if '127.0.0.1' in (self.bind_address, bind_address):
                    self.bind_address = '127.0.0.1'
                else:
                    self.bind_address = bind_address
            
            # Restart if was running
            if was_running:
                return self._start_internal()
            
            return {'success': True, 'message': 'UDP ports updated, server not running'}
    
    def _start_internal(self) -> Dict[str, Any]:
        """Internal start method (must be called with lock held)"""
        if self.process is not None and self.process.poll() is None:
            return {'success': False, 'error': 'Server is already running'}
        
        try:
            binary_path = _resolve_wg_tcp_tunnel_binary()
            bind_address = _validated_bind_address(self.bind_address)
            tcp_port = _validated_listen_port(self.tcp_port, 'TCP port')
            
            # Build command
            # wg-tcp-tunnel uses -T for src-tcp and -u for dst-udp
            cmd = [
                binary_path,
                '-T', f'{bind_address}:{tcp_port}'
            ]
            
            # Add UDP destinations
            # Multiple -u flags enable routing mode (clients send 2-byte port identifier)
            for udp_port in self.udp_ports:
                udp_port = _validated_listen_port(udp_port, 'UDP port')
                cmd.extend(['-u', f'127.0.0.1:{udp_port}'])
            
            # Add WebSocket transport mode flag if enabled
            if self.use_websocket:
                cmd.append('--web-socket')
            
            # Add TLS flags if enabled
            if self.use_tls:
                cmd.append('--tls')
                
                # SSL Certificate Resolution (following standard priority order):
                # 1. Explicit user-provided paths (tls_cert_path, tls_key_path)
                # 2. Standard SSL locations via SSLCertManager
                # 3. Auto-generate self-signed certificate as fallback
                if not self.tls_cert_path or not self.tls_key_path:
                    logger.info(f"No explicit TLS certificate provided for {self.config_name}, checking standard locations...")
                    
                    # Try to find certificates in standard locations
                    standard_certs = get_ssl_certificates()
                    
                    if standard_certs:
                        self.tls_cert_path, self.tls_key_path = standard_certs
                        self._auto_generated_cert = False
                        logger.info(f"Using SSL certificates from standard location: {self.tls_cert_path}")
                    else:
                        # No standard certs found, auto-generate self-signed
                        logger.info(f"No standard SSL certificates found, generating self-signed certificate for {self.config_name}...")
                        try:
                            self.tls_cert_path, self.tls_key_path = generate_self_signed_cert(self.config_name)
                            self._auto_generated_cert = True
                            logger.info(f"Using auto-generated self-signed certificate: {self.tls_cert_path}")
                        except Exception as e:
                            error_msg = f"Failed to generate self-signed certificate: {e}"
                            logger.error(error_msg)
                            return {'success': False, 'error': error_msg}

                self.tls_cert_path = _resolve_tls_path(self.tls_cert_path)
                self.tls_key_path = _resolve_tls_path(self.tls_key_path)
                cmd.extend(['--tls-cert', self.tls_cert_path])
                cmd.extend(['--tls-key', self.tls_key_path])
                if self.tls_ca_path:
                    self.tls_ca_path = _resolve_tls_path(self.tls_ca_path)
                    cmd.extend(['--tls-ca', self.tls_ca_path])
            
            # Build environment with connection management and multithreading settings
            # wg-tcp-tunnel reads these environment variables:
            # - MAX_CONNECTIONS: Maximum concurrent TCP connections per UDP source
            # - MAX_QUEUE_SIZE: Maximum queue size per connection
            # - WG_TCP_TUNNEL_THREADS: Number of worker threads (default: auto-detect CPU count)
            # - WG_TCP_TUNNEL_CPU_AFFINITY: Comma-separated CPU list for thread affinity (Linux only)
            env = os.environ.copy()
            
            max_conn = self.max_connections or self.DEFAULT_MAX_CONNECTIONS
            max_queue = self.max_queue_size or self.DEFAULT_MAX_QUEUE_SIZE
            
            env['MAX_CONNECTIONS'] = str(max_conn)
            env['MAX_QUEUE_SIZE'] = str(max_queue)
            
            # Set multithreading configuration if provided
            if self.thread_count is not None:
                env['WG_TCP_TUNNEL_THREADS'] = str(self.thread_count)
            
            if self.cpu_affinity is not None:
                affinity = str(self.cpu_affinity).strip()
                if not _CPU_AFFINITY_RE.fullmatch(affinity):
                    raise ValueError(f"Invalid CPU affinity: {self.cpu_affinity}")
                env['WG_TCP_TUNNEL_CPU_AFFINITY'] = affinity
            
            if self.routing_enabled:
                logger.info(f"Starting wg-tcp-tunnel server: TCP port {self.tcp_port} -> UDP ports {self.udp_ports} (routing mode, websocket: {self.use_websocket}, tls: {self.use_tls})")
            else:
                logger.info(f"Starting wg-tcp-tunnel server: TCP port {self.tcp_port} -> UDP port {self.wireguard_port} (websocket: {self.use_websocket}, tls: {self.use_tls})")
            logger.info(f"Connection limits: max_connections={max_conn}, max_queue_size={max_queue}")
            logger.debug(f"Command: {' '.join(cmd)}")
            
            # Start process with environment variables
            self.process = subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                stdin=subprocess.DEVNULL,
                env=env,
                start_new_session=True
            )
            
            logger.info(f"wg-tcp-tunnel server started with PID {self.process.pid}")
            
            return {
                'success': True,
                'pid': self.process.pid,
                'tcp_port': self.tcp_port,
                'wireguard_port': self.wireguard_port,
                'max_connections': max_conn,
                'max_queue_size': max_queue
            }
            
        except FileNotFoundError:
            error_msg = "wg-tcp-tunnel binary not found"
            logger.error(error_msg)
            return {'success': False, 'error': error_msg}
        except Exception as e:
            error_msg = f"Failed to start wg-tcp-tunnel server: {str(e)}"
            logger.error(error_msg)
            return {'success': False, 'error': error_msg}
    
    def _stop_internal(self) -> Dict[str, Any]:
        """Internal stop method (must be called with lock held)"""
        if self.process is None:
            return {'success': True, 'message': 'Server is not running'}
        
        if self.process.poll() is not None:
            self.process = None
            return {'success': True, 'message': 'Server has already stopped'}
        
        try:
            pid = self.process.pid
            logger.info(f"Stopping wg-tcp-tunnel server (PID {pid})")
            
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                logger.warning(f"Server did not terminate gracefully, forcing kill")
                self.process.kill()
                self.process.wait(timeout=2)
            
            self.process = None
            
            logger.info("wg-tcp-tunnel server stopped")
            return {'success': True, 'pid': pid}
            
        except Exception as e:
            error_msg = f"Failed to stop server: {str(e)}"
            logger.error(error_msg)
            return {'success': False, 'error': error_msg}
    
    def _find_binary(self) -> str:
        """Find the wg-tcp-tunnel binary"""
        return _resolve_wg_tcp_tunnel_binary()


class WgTcpTunnelManager:
    """
    Singleton manager for wg-tcp-tunnel servers.
    
    Supports two modes:
    1. Single server per config (legacy): Each config has its own TCP port
    2. Shared server mode: Multiple configs share a TCP port (routing mode)
       - The server uses 2-byte port identifier routing
       - Clients send UDP destination port at connection start
    
    Servers are tracked by TCP port to enable port sharing.
    Routes are tracked by config_name for easy lookup.
    """
    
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
        # Track servers by TCP port (enables shared servers)
        self._servers_by_port: Dict[int, WgTcpTunnelServer] = {}  # tcp_port -> server
        # Track routes by config_name for easy lookup
        self._routes: Dict[str, WgTcpTunnelRoute] = {}  # config_name -> route
        # Also keep legacy config_name -> server mapping for backwards compatibility
        self._servers: Dict[str, WgTcpTunnelServer] = {}  # config_name -> server (legacy)
        self._db = None
        self._initialized = True
        logger.info("WgTcpTunnelManager initialized")
        # Routes are loaded asynchronously via load_routes() called from the
        # FastAPI lifespan, so asyncpg connections stay on the uvicorn event
        # loop instead of being re-entered through asyncio.run().
    
    async def _get_db(self):
        """Get database manager (lazy initialization).

        Must be awaited on the uvicorn event loop: the asyncpg pool (and the
        aiosqlite connection) is bound to the loop that created it, so driving
        it from a foreign loop — as ``_run_async`` used to do with
        ``asyncio.run()`` in a worker thread — fails with "Future attached to
        a different loop" (and, when two calls race, asyncpg's "another
        operation is in progress").
        """
        if self._db is None:
            try:
                from ..DataBase.Accessors import get_db
                self._db = await get_db()
            except ImportError:
                logger.warning("Could not import database manager")
        return self._db
    
    async def load_routes(self):
        """Load persisted routes from database on startup.
        
        Must be called from the uvicorn event loop (e.g. FastAPI lifespan)
        so asyncpg connections stay on their owning loop instead of being
        re-entered through asyncio.run() in a thread pool.
        
        Groups routes by TCP port to enable shared server mode.
        """
        try:
            from ..DataBase.Accessors import get_db
            self._db = await get_db()
            db = self._db
            if db is None:
                logger.debug("Database not available, skipping route loading")
                return
            
            routes = None
            if hasattr(db, 'get_all_wgtcptunnel_routes'):
                method = db.get_all_wgtcptunnel_routes
                import inspect
                if inspect.iscoroutinefunction(method):
                    routes = await method()
                else:
                    routes = method()
            
            if routes:
                logger.info(f"Loading {len(routes)} wg-tcp-tunnel routes from database")
                
                # First pass: load all routes into memory
                routes_by_port: Dict[int, List[Dict]] = {}
                for route_data in routes:
                    config_name = route_data['config_name']
                    tcp_port = route_data['tcp_port']
                    wireguard_port = route_data['wireguard_port']
                    
                    # Create route object
                    route = WgTcpTunnelRoute(
                        config_name=config_name,
                        tcp_port=tcp_port,
                        wireguard_port=wireguard_port
                    )
                    self._routes[config_name] = route
                    
                    # Group by TCP port
                    if tcp_port not in routes_by_port:
                        routes_by_port[tcp_port] = []
                    routes_by_port[tcp_port].append(route_data)
                    
                    logger.debug(f"Loaded route {config_name}: TCP {tcp_port} -> WG {wireguard_port}")
                
                # Second pass: create servers (one per TCP port)
                for tcp_port, port_routes in routes_by_port.items():
                    # Use settings from first route for server config
                    first_route = port_routes[0]
                    use_websocket = bool(first_route.get('use_websocket', 0))
                    max_connections = first_route.get('max_connections')
                    max_queue_size = first_route.get('max_queue_size')
                    use_tls = bool(first_route.get('use_tls', 0))
                    tls_cert_path = first_route.get('tls_cert_path')
                    tls_key_path = first_route.get('tls_key_path')
                    tls_ca_path = first_route.get('tls_ca_path')
                    thread_count = first_route.get('thread_count')
                    cpu_affinity = first_route.get('cpu_affinity')
                    bind_address = first_route.get('bind_address', '0.0.0.0')
                    
                    # Get all UDP ports for this TCP port
                    udp_ports = sorted(set(r['wireguard_port'] for r in port_routes))
                    
                    # Create server with all UDP ports
                    server = WgTcpTunnelServer(
                        tcp_port, udp_ports[0],  # wireguard_port is first UDP port (for legacy compat)
                        max_connections=max_connections,
                        max_queue_size=max_queue_size,
                        use_websocket=use_websocket,
                        use_tls=use_tls,
                        tls_cert_path=tls_cert_path,
                        tls_key_path=tls_key_path,
                        tls_ca_path=tls_ca_path,
                        config_name=f"shared_{tcp_port}" if len(udp_ports) > 1 else first_route['config_name'],
                        udp_ports=udp_ports,
                        thread_count=thread_count,
                        cpu_affinity=cpu_affinity,
                        bind_address=bind_address
                    )
                    
                    # Track server by port
                    self._servers_by_port[tcp_port] = server
                    
                    # Also track by config name for legacy compatibility
                    for route_data in port_routes:
                        self._servers[route_data['config_name']] = server
                    
                    start_result = server.start()
                    
                    if start_result.get('success'):
                        if server.routing_enabled:
                            logger.info(f"Started shared server on TCP {tcp_port} -> UDP ports {udp_ports} ({len(port_routes)} configs)")
                        else:
                            logger.info(f"Started server on TCP {tcp_port} -> UDP {udp_ports[0]} (websocket={use_websocket}, tls={use_tls})")
                        
                        # If TLS is enabled and certs were auto-generated, save them
                        if use_tls and server.tls_cert_path and server.tls_key_path:
                            if not tls_cert_path or not tls_key_path:
                                for route_data in port_routes:
                                    await self._save_route_to_db(
                                        route_data['config_name'], tcp_port, route_data['wireguard_port'],
                                        use_websocket, max_connections, max_queue_size,
                                        use_tls, server.tls_cert_path, server.tls_key_path, server.tls_ca_path,
                                        thread_count, cpu_affinity, bind_address
                                    )
                                logger.info(f"Saved auto-generated certificate paths to database for TCP port {tcp_port}")
                    else:
                        logger.error(f"Failed to start server on TCP {tcp_port}: {start_result.get('error')}")
                    
                logger.info(f"Started {len(self._servers_by_port)} wg-tcp-tunnel servers for {len(self._routes)} routes")
        except Exception as e:
            logger.error(f"Failed to load wg-tcp-tunnel routes from database: {e}")
    
    async def _save_route_to_db(self, config_name: str, tcp_port: int, wireguard_port: int,
                          use_websocket: bool = False, max_connections: int = None, 
                          max_queue_size: int = None,
                          use_tls: bool = False, tls_cert_path: str = None,
                          tls_key_path: str = None, tls_ca_path: str = None,
                          thread_count: int = None, cpu_affinity: str = None,
                          bind_address: str = "0.0.0.0") -> bool:
        """Save a route to the database with all settings (async, uvicorn loop)."""
        try:
            db = await self._get_db()
            if db is None:
                logger.warning("Database not available, route will not persist")
                return False
            
            if hasattr(db, 'save_wgtcptunnel_route'):
                method = db.save_wgtcptunnel_route
                import inspect
                # Check if the method signature supports thread_count and cpu_affinity
                # If not, call without them (backward compatibility)
                sig = inspect.signature(method)
                params = list(sig.parameters.keys())
                
                if 'thread_count' in params and 'cpu_affinity' in params:
                    # New signature with multithreading support
                    if inspect.iscoroutinefunction(method):
                        return await method(
                            config_name, tcp_port, wireguard_port, 
                            use_websocket, max_connections, max_queue_size,
                            use_tls, tls_cert_path, tls_key_path, tls_ca_path,
                            thread_count, cpu_affinity, bind_address
                        )
                    else:
                        return method(
                            config_name, tcp_port, wireguard_port,
                            use_websocket, max_connections, max_queue_size,
                            use_tls, tls_cert_path, tls_key_path, tls_ca_path,
                            thread_count, cpu_affinity, bind_address
                        )
                else:
                    # Old signature without multithreading support (backward compatibility)
                    if inspect.iscoroutinefunction(method):
                        return await method(
                            config_name, tcp_port, wireguard_port, 
                            use_websocket, max_connections, max_queue_size,
                            use_tls, tls_cert_path, tls_key_path, tls_ca_path
                        )
                    else:
                        return method(
                            config_name, tcp_port, wireguard_port,
                            use_websocket, max_connections, max_queue_size,
                            use_tls, tls_cert_path, tls_key_path, tls_ca_path
                        )
            return False
        except Exception as e:
            logger.error(f"Failed to save wg-tcp-tunnel route to database: {e}")
            return False
    
    async def _delete_route_from_db(self, config_name: str) -> bool:
        """Delete a route from the database (async, uvicorn loop)."""
        try:
            db = await self._get_db()
            if db is None:
                return False
            
            if hasattr(db, 'delete_wgtcptunnel_route'):
                method = db.delete_wgtcptunnel_route
                import inspect
                if inspect.iscoroutinefunction(method):
                    return await method(config_name)
                else:
                    return method(config_name)
            return False
        except Exception as e:
            logger.error(f"Failed to delete wg-tcp-tunnel route from database: {e}")
            return False
    
    def _get_routes_for_port(self, tcp_port: int) -> List[WgTcpTunnelRoute]:
        """Get all routes that use a specific TCP port"""
        return [route for route in self._routes.values() if route.tcp_port == tcp_port]
    
    def _get_udp_ports_for_tcp_port(self, tcp_port: int) -> List[int]:
        """Get all UDP ports used by routes on a specific TCP port"""
        routes = self._get_routes_for_port(tcp_port)
        return sorted(set(route.wireguard_port for route in routes))
    
    def _update_shared_server(self, tcp_port: int) -> Dict[str, Any]:
        """Update a shared server with the current routes for its TCP port"""
        udp_ports = self._get_udp_ports_for_tcp_port(tcp_port)
        
        if not udp_ports:
            # No routes left, stop and remove server
            if tcp_port in self._servers_by_port:
                result = self._servers_by_port[tcp_port].stop()
                del self._servers_by_port[tcp_port]
                return result
            return {'success': True, 'message': 'No server to update'}
        
        if tcp_port in self._servers_by_port:
            # Update existing server with new ports
            server = self._servers_by_port[tcp_port]
            return server.update_udp_ports(udp_ports)
        
        return {'success': True, 'message': 'No server exists yet'}
    
    async def enable(self, config_name: str, tcp_port: int, wireguard_port: int = 51820,
               max_connections: Optional[int] = None, max_queue_size: Optional[int] = None,
               use_websocket: bool = False,
               use_tls: bool = False, tls_cert_path: Optional[str] = None,
               tls_key_path: Optional[str] = None, tls_ca_path: Optional[str] = None,
               thread_count: Optional[int] = None, cpu_affinity: Optional[str] = None,
               bind_address: str = "0.0.0.0") -> Dict[str, Any]:
        """
        Enable wg-tcp-tunnel for a WireGuard configuration.
        
        If another config already uses the same TCP port, the server will be updated
        to use routing mode (multiple UDP destinations). Clients connecting to shared
        servers must send a 2-byte big-endian UDP port identifier at connection start.
        
        Args:
            config_name: The WireGuard configuration name
            tcp_port: The TCP port to listen on
            wireguard_port: The WireGuard UDP port to forward to (default: 51820)
            max_connections: Maximum concurrent TCP connections per UDP source (default: 100)
            max_queue_size: Maximum queue size per connection (default: 1000)
            use_websocket: Enable WebSocket transport mode (default: False)
            use_tls: Enable TLS encryption (default: False)
            tls_cert_path: Path to TLS certificate file (optional)
            tls_key_path: Path to TLS private key file (optional)
            tls_ca_path: Path to CA certificate file for client verification (optional)
            thread_count: Number of worker threads (default: auto-detect CPU count)
            cpu_affinity: Comma-separated CPU list for thread affinity (Linux only, optional)
            bind_address: Address to bind the TCP listener to (default: 0.0.0.0).
                Cloudflare-fronted routes pass 127.0.0.1 so the raw TCP port is
                only reachable through the Cloudflare carrier. When a config
                shares a TCP port with an existing loopback-bound server, the
                port stays loopback-bound.

        TLS Certificate Resolution (when use_tls=True and no explicit paths provided):
            1. Explicit paths (tls_cert_path, tls_key_path) - highest priority
            2. Standard SSL locations via SSLCertManager:
               - /WireGate/SSL_CERT/cert.pem & key.pem
               - ./SSL_CERT/cert.pem & key.pem
               - ./configs/ssl/cert.pem & key.pem
               - /etc/ssl/wiregate/cert.pem & key.pem
            3. Auto-generate self-signed certificate as fallback
        
        Returns:
            Result dict with success status and details
        """
        # Validate TLS configuration - only check if explicit paths are provided
        if use_tls:
            # Map user paths onto constant allowlisted paths, then existence-check
            # only those allowlisted strings (never the raw request path).
            try:
                if tls_cert_path:
                    safe_cert = _resolve_tls_path(tls_cert_path)
                    if not os.path.isfile(safe_cert):
                        return {'success': False, 'error': 'TLS certificate file not found'}
                    tls_cert_path = safe_cert
                if tls_key_path:
                    safe_key = _resolve_tls_path(tls_key_path)
                    if not os.path.isfile(safe_key):
                        return {'success': False, 'error': 'TLS key file not found'}
                    tls_key_path = safe_key
                if tls_ca_path:
                    safe_ca = _resolve_tls_path(tls_ca_path)
                    if not os.path.isfile(safe_ca):
                        return {'success': False, 'error': 'TLS CA file not found'}
                    tls_ca_path = safe_ca
            except ValueError as e:
                return {'success': False, 'error': str(e)}
            # Note: If no cert/key paths provided, server will check standard locations or auto-generate
        
        # In-memory route/server bookkeeping and the wg-tcp-tunnel process
        # lifecycle happen under the lock; the asyncpg persist happens AFTER
        # the lock is released.  Awaiting while holding a threading.Lock would
        # freeze the whole uvicorn event loop the moment a second request
        # (status/routes/enable/disable) blocks on the same lock.
        with self._lock:
            # Check if this config already has a route
            old_tcp_port = None
            if config_name in self._routes:
                old_tcp_port = self._routes[config_name].tcp_port
            
            # Create/update the route
            route = WgTcpTunnelRoute(
                config_name=config_name,
                tcp_port=tcp_port,
                wireguard_port=wireguard_port
            )
            self._routes[config_name] = route
            
            # If the TCP port changed, update the old port's server
            if old_tcp_port is not None and old_tcp_port != tcp_port:
                self._update_shared_server(old_tcp_port)
            
            # Get all UDP ports for this TCP port (including the new one)
            udp_ports = self._get_udp_ports_for_tcp_port(tcp_port)
            
            # Check if a server already exists for this TCP port
            if tcp_port in self._servers_by_port:
                # Update existing server with new UDP ports
                server = self._servers_by_port[tcp_port]
                result = server.update_udp_ports(udp_ports, bind_address=bind_address)
                
                # Update legacy mapping
                self._servers[config_name] = server
                
                if result.get('success'):
                    logger.info(f"Added route to shared TCP tunnel: {config_name} on port {tcp_port} -> UDP {wireguard_port} (total routes: {len(udp_ports)})")
                    
                    # Add routing mode info to result
                    result['routing_enabled'] = server.routing_enabled
                    result['udp_ports'] = udp_ports
            else:
                # Create new server for this TCP port
                server = WgTcpTunnelServer(
                    tcp_port, wireguard_port,
                    max_connections=max_connections,
                    max_queue_size=max_queue_size,
                    use_websocket=use_websocket,
                    use_tls=use_tls,
                    tls_cert_path=tls_cert_path,
                    tls_key_path=tls_key_path,
                    tls_ca_path=tls_ca_path,
                    config_name=config_name,
                    udp_ports=udp_ports,
                    thread_count=thread_count,
                    cpu_affinity=cpu_affinity,
                    bind_address=bind_address
                )
                
                # Track by both TCP port and config name
                self._servers_by_port[tcp_port] = server
                self._servers[config_name] = server
                
                result = server.start()
                
                if result.get('success'):
                    logger.info(f"Saved TCP tunnel route to database: {config_name} (TLS: {use_tls}, cert: {server.tls_cert_path})")
                    
                    # Add routing mode info to result
                    result['routing_enabled'] = server.routing_enabled
                    result['udp_ports'] = udp_ports
            
            persist = result.get('success', False)
            # Use the server's actual paths (which may have been auto-generated)
            actual_cert_path = server.tls_cert_path
            actual_key_path = server.tls_key_path
            actual_ca_path = server.tls_ca_path
            persist_bind = server.bind_address

        if persist:
            # Best-effort persistence — must not run while holding the lock.
            await self._save_route_to_db(
                config_name, tcp_port, wireguard_port,
                use_websocket, max_connections, max_queue_size,
                use_tls, actual_cert_path, actual_key_path, actual_ca_path,
                thread_count, cpu_affinity, persist_bind
            )
        
        return result
    
    async def disable(self, config_name: str) -> Dict[str, Any]:
        """
        Disable wg-tcp-tunnel for a WireGuard configuration.
        
        If other configs share the same TCP port, the server will be updated
        to remove this config's UDP port from the routing map.
        
        Args:
            config_name: The WireGuard configuration name
        
        Returns:
            Result dict with success status and details
        """
        with self._lock:
            if config_name not in self._routes:
                result = {'success': True, 'message': 'No route configured'}
            else:
                # Get the TCP port before removing the route
                route = self._routes.pop(config_name)
                tcp_port = route.tcp_port
                
                # Remove from legacy mapping
                self._servers.pop(config_name, None)
                
                # Check if other routes still use this TCP port
                remaining_routes = self._get_routes_for_port(tcp_port)
                
                if remaining_routes:
                    # Other configs still use this port - update the shared server
                    udp_ports = [r.wireguard_port for r in remaining_routes]
                    if tcp_port in self._servers_by_port:
                        server = self._servers_by_port[tcp_port]
                        result = server.update_udp_ports(udp_ports)
                        logger.info(f"Updated shared server on port {tcp_port}: removed {config_name}, {len(remaining_routes)} routes remaining")
                    else:
                        result = {'success': True, 'message': f'Route removed, {len(remaining_routes)} routes remaining on port {tcp_port}'}
                else:
                    # No routes left for this port - stop and remove the server
                    if tcp_port in self._servers_by_port:
                        server = self._servers_by_port.pop(tcp_port)
                        result = server.stop()
                        logger.info(f"Stopped TCP tunnel server on port {tcp_port}: no routes remaining")
                    else:
                        result = {'success': True, 'message': 'Route removed'}

        # Best-effort persistence — asyncpg I/O must not run while holding the
        # threading.Lock (awaiting there freezes the uvicorn event loop).
        await self._delete_route_from_db(config_name)
        return result
    
    def get_status(self, config_name: Optional[str] = None) -> Dict[str, Any]:
        """
        Get the status of wg-tcp-tunnel server(s).
        
        Args:
            config_name: Optional config name. If None, returns all statuses.
        
        Returns:
            Status dict
        """
        with self._lock:
            if config_name:
                if config_name not in self._servers:
                    return {'running': False, 'message': 'No server configured'}
                return self._servers[config_name].get_status()
            
            running_count = sum(1 for server in self._servers.values() if server.is_running)
            return {
                'servers': {
                    name: server.get_status()
                    for name, server in self._servers.items()
                },
                'count': len(self._servers),
                'route_count': len(self._routes),
                'running_count': running_count
            }
    
    async def get_routes(self) -> List[Dict[str, Any]]:
        """Get all configured routes (async — DB read must stay on the uvicorn loop)"""
        # Snapshot the in-memory state under the lock; the asyncpg read happens
        # after the lock is released (awaiting inside a threading.Lock freezes
        # the event loop when a concurrent request contends on the lock).
        with self._lock:
            snapshot = [
                (route, self._servers_by_port.get(route.tcp_port),
                 [r.config_name for r in self._get_routes_for_port(route.tcp_port)])
                for route in self._routes.values()
            ]

        # Get route settings from database to ensure we have individual route settings
        db_routes = {}
        try:
            db = await self._get_db()
            if db and hasattr(db, 'get_all_wgtcptunnel_routes'):
                method = db.get_all_wgtcptunnel_routes
                import inspect
                if inspect.iscoroutinefunction(method):
                    db_route_list = await method()
                else:
                    db_route_list = method()
                
                # Create a dict keyed by config_name for quick lookup
                for db_route in db_route_list:
                    db_routes[db_route['config_name']] = db_route
        except Exception as e:
            logger.warning(f"Failed to get route settings from database: {e}")
        
        routes = []
        for route, server, shared_configs in snapshot:
            # Get transport settings - prefer database settings for individual route,
            # fall back to server settings
            use_websocket = False
            use_tls = False
            running = False
            routing_enabled = False
            
            # Try to get settings from database first (route-specific)
            if route.config_name in db_routes:
                db_route = db_routes[route.config_name]
                use_websocket = bool(db_route.get('use_websocket', 0))
                use_tls = bool(db_route.get('use_tls', 0))
            elif server:
                # Fall back to server settings
                use_websocket = bool(getattr(server, 'use_websocket', False))
                use_tls = bool(getattr(server, 'use_tls', False))
            
            # Get running status from server
            if server:
                running = bool(getattr(server, 'is_running', False))
                routing_enabled = bool(getattr(server, 'routing_enabled', False))
            
            routes.append({
                'config_name': route.config_name,
                'tcp_port': route.tcp_port,
                'wireguard_port': route.wireguard_port,
                'running': running,
                'routing_enabled': routing_enabled,
                'shared_with': [c for c in shared_configs if c != route.config_name],
                'use_websocket': use_websocket,
                'use_tls': use_tls
            })
        return routes
    
    def get_route(self, config_name: str) -> Optional[WgTcpTunnelRoute]:
        """Get the route for a specific configuration"""
        with self._lock:
            return self._routes.get(config_name)
    
    def get_server(self, config_name: str) -> Optional[WgTcpTunnelServer]:
        """Get the server for a specific configuration"""
        with self._lock:
            return self._servers.get(config_name)
    
    def stop_all(self) -> Dict[str, Any]:
        """Stop all wg-tcp-tunnel servers"""
        with self._lock:
            results = {}
            for name, server in self._servers.items():
                results[name] = server.stop()
            return results


# Global manager instance
_manager: Optional[WgTcpTunnelManager] = None


def get_wgtcptunnel_manager() -> WgTcpTunnelManager:
    """Get the global WgTcpTunnelManager instance"""
    global _manager
    if _manager is None:
        _manager = WgTcpTunnelManager()
    return _manager


# ============================================================================
# Convenience Functions
# ============================================================================

async def enable_wgtcptunnel(
    config_name: str,
    tcp_port: int,
    wireguard_port: int = 51820,
    max_connections: Optional[int] = None,
    max_queue_size: Optional[int] = None,
    use_websocket: bool = False,
    use_tls: bool = False,
    tls_cert_path: Optional[str] = None,
    tls_key_path: Optional[str] = None,
    tls_ca_path: Optional[str] = None,
    thread_count: Optional[int] = None,
    cpu_affinity: Optional[str] = None
) -> Dict[str, Any]:
    """
    Enable wg-tcp-tunnel for a WireGuard configuration.
    
    Args:
        config_name: The WireGuard configuration name
        tcp_port: The TCP port to listen on
        wireguard_port: The WireGuard UDP port to forward to (default: 51820)
        max_connections: Maximum concurrent TCP connections per UDP source (default: 100)
        max_queue_size: Maximum queue size per connection (default: 1000)
        use_websocket: Enable WebSocket transport mode (default: False)
        use_tls: Enable TLS encryption (default: False)
        tls_cert_path: Path to TLS certificate file (required if use_tls is True)
        tls_key_path: Path to TLS private key file (required if use_tls is True)
        tls_ca_path: Path to CA certificate file for client verification (optional)
        thread_count: Number of worker threads (default: auto-detect CPU count)
        cpu_affinity: Comma-separated CPU list for thread affinity (Linux only, optional)
    
    Returns:
        Result dict with success status and details
    """
    manager = get_wgtcptunnel_manager()
    return await manager.enable(
        config_name, tcp_port, wireguard_port, 
        max_connections, max_queue_size, use_websocket,
        use_tls, tls_cert_path, tls_key_path, tls_ca_path,
        thread_count, cpu_affinity
    )


async def disable_wgtcptunnel(config_name: str) -> Dict[str, Any]:
    """
    Disable wg-tcp-tunnel for a WireGuard configuration.
    
    Args:
        config_name: The WireGuard configuration name
    
    Returns:
        Result dict with success status and details
    """
    manager = get_wgtcptunnel_manager()
    return await manager.disable(config_name)


def get_wgtcptunnel_status(config_name: Optional[str] = None) -> Dict[str, Any]:
    """
    Get the status of wg-tcp-tunnel server(s).
    
    Args:
        config_name: Optional config name. If None, returns all statuses.
    
    Returns:
        Status dict
    """
    manager = get_wgtcptunnel_manager()
    return manager.get_status(config_name)


async def get_wgtcptunnel_routes() -> List[Dict[str, Any]]:
    """
    Get all configured wg-tcp-tunnel routes.
    
    Returns:
        List of route configurations
    """
    manager = get_wgtcptunnel_manager()
    return await manager.get_routes()

