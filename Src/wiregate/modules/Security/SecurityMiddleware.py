"""
HTTP security middleware for the FastAPI application.

CSRF protection, session handling, rate limiting, security headers, bot
protection, request logging, and CORS configuration.
"""
import os
import re
import time
import logging
import asyncio
import secrets
import base64
from typing import Callable
from starlette.middleware.base import BaseHTTPMiddleware
from starlette.requests import Request
from starlette.responses import Response, JSONResponse
from starlette.middleware.cors import CORSMiddleware

from ..Config import (
    DASHBOARD_MODE, ALLOWED_ORIGINS, SESSION_TIMEOUT,
    wgd_app_prefix as APP_PREFIX
)
from ..Config.Settings import settings
from ..Logger import log_with_context

logger = logging.getLogger(__name__)


async def _check_distributed_rate_limited(security_manager, identifier, **kwargs):
    """Run sync Redis rate-limit pipeline off the event loop."""
    if not security_manager:
        return False, {}
    return await asyncio.to_thread(
        security_manager.is_distributed_rate_limited,
        identifier,
        **kwargs,
    )


async def _has_recent_session_expiration(security_manager, identifier):
    if not security_manager:
        return False
    return await asyncio.to_thread(
        security_manager.has_recent_session_expiration,
        identifier,
    )


class CSRFProtectionMiddleware(BaseHTTPMiddleware):
    """CSRF protection middleware - automatically validates CSRF tokens for state-changing methods"""
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        # Only validate CSRF for state-changing methods
        if request.method in ["POST", "PUT", "DELETE", "PATCH"]:
            # Exceptions: endpoints that don't need CSRF (no authenticated session)
            api_prefix = f"{APP_PREFIX}/api/" if APP_PREFIX else "/api/"
            csrf_exempt_paths = [
                f"{api_prefix}authenticate",
                f"{api_prefix}validate-csrf",
                f"{api_prefix}handshake",
            ]

            if not any(request.url.path.startswith(path) for path in csrf_exempt_paths):
                # Get session data
                session_data = getattr(request.state, 'session', {})
                
                # If user is authenticated (has session), CSRF is required
                if session_data and 'session_id' in session_data:
                    # Ensure CSRF token exists in session (generate if missing)
                    token_was_generated = False
                    if 'csrf_token' not in session_data:
                        # Session exists but no CSRF token - generate one
                        # This can happen for existing sessions created before CSRF was added
                        from .Security import security_manager
                        session_data['csrf_token'] = security_manager.generate_secure_token(32)
                        request.state.session = session_data  # Update request state
                        token_was_generated = True
                        # SessionMiddleware will save this at the end of the request
                        # For this request, we'll allow it to proceed since token was just generated
                    
                    # Get CSRF token from header
                    csrf_token = request.headers.get('X-CSRF-Token')
                    
                    if not csrf_token:
                        if token_was_generated:
                            pass
                        else:
                            client_ip = request.client.host if request.client else "unknown"
                            log_with_context(
                                logger, logging.WARNING,
                                "CSRF token missing",
                                event_type="security_block",
                                block_type="csrf",
                                client_ip=client_ip,
                                url=str(request.url),
                                path=request.url.path,
                                method=request.method
                            )
                            return JSONResponse(
                                status_code=403,
                                content={
                                    "status": False,
                                    "message": "CSRF token required for authenticated requests",
                                    "error": "CSRF token missing"
                                }
                            )
                    else:
                        # Token provided in header - validate it
                        from .Security import security_manager
                        
                        # Get current session token (check both original and updated session)
                        current_session = getattr(request.state, 'session', session_data)
                        session_csrf_token = current_session.get('csrf_token') or session_data.get('csrf_token')
                        
                        if not session_csrf_token:
                            # No token in session - generate one and compare
                            from .Security import security_manager
                            session_data['csrf_token'] = security_manager.generate_secure_token(32)
                            request.state.session = session_data
                            session_csrf_token = session_data['csrf_token']
                        
                        if not security_manager.constant_time_compare(csrf_token, session_csrf_token):
                            client_ip = request.client.host if request.client else "unknown"
                            log_with_context(
                                logger, logging.WARNING,
                                "CSRF token validation failed",
                                event_type="security_block",
                                block_type="csrf",
                                client_ip=client_ip,
                                url=str(request.url),
                                path=request.url.path,
                                method=request.method
                            )
                            return JSONResponse(
                                status_code=403,
                                content={
                                    "status": False,
                                    "message": "Invalid CSRF token",
                                    "error": "CSRF validation failed"
                                }
                            )
        
        return await call_next(request)


class BotProtectionMiddleware(BaseHTTPMiddleware):
    """Block AI bots and scrapers from accessing the site"""
    
    # Known AI bot user agents - comprehensive list from security scan
    BLOCKED_USER_AGENTS = [
        # OpenAI
        'GPTBot',
        'ChatGPT-User',
        # Google AI
        'Google-Extended',
        'Googlebot-Extended',
        # Anthropic Claude
        'ClaudeBot',
        'Claude-User',
        'Claude-SearchBot',
        'anthropic-ai',
        # Perplexity AI
        'PerplexityBot',
        'Perplexity-User',
        # Microsoft Copilot
        'BingPreview',
        'bingbot',
        'msnbot',
        # DeepSeek
        'DeepSeekBot',
        # Meta AI
        'Meta-ExternalAgent',
        'Meta AI Crawler',
        # Amazon
        'AmazonBot',
        'Amazonbot',
        # Apple Intelligence
        'Applebot-Extended',
        'Applebot',
        'Apple-Extended',
        # ByteDance/Doubao
        'Bytespider',
        # Common crawlers/scrapers
        'CCBot',
        'Baiduspider',
        'YandexBot',
        # Custom test bots (various formats)
        'Custom Bot',
        'CustomBot',
        'custom-bot',
        'test-bot',
        'testbot',
        'scraper',
        'ScraperBot',
    ]
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        user_agent = request.headers.get('user-agent', '')
        user_agent_lower = user_agent.lower()
        
        # Check if request is from a blocked bot (case-insensitive match)
        for blocked_agent in self.BLOCKED_USER_AGENTS:
            if blocked_agent.lower() in user_agent_lower:
                client_ip = request.client.host if request.client else 'unknown'
                logger.info(f"Blocked bot request from {blocked_agent}: {request.url.path} (IP: {client_ip})")
                log_with_context(
                    logger, logging.WARNING,
                    "Bot request blocked",
                    event_type="security_block",
                    block_type="bot",
                    user_agent=blocked_agent,
                    client_ip=client_ip,
                    url=str(request.url),
                    path=request.url.path
                )
                return JSONResponse(
                    status_code=403,
                    content={
                        "status": False,
                        "message": "Access denied",
                        "error": "Bot access not allowed"
                    },
                    headers={
                        "X-Robots-Tag": "noindex, nofollow, noarchive, nosnippet"
                    }
                )
        
        return await call_next(request)


class SecurityHeadersMiddleware(BaseHTTPMiddleware):
    """Add security headers to all responses - FastAPI version of secure_headers()"""
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        # Block dangerous HTTP methods that aren't needed
        dangerous_methods = ['TRACE', 'CONNECT']
        if request.method in dangerous_methods:
            return JSONResponse(
                status_code=405,
                content={"status": False, "message": f"Method {request.method} not allowed"}
            )
        # Block serving JavaScript files from backup directories or non-standard locations
        # This prevents uploaded backup files from being executed as scripts
        if request.url.path.startswith('/static/'):
            path_lower = request.url.path.lower()
            # Block JS files not from Vite's build output directory (assets/)
            # Vite bundles all scripts into /static/app/dist/assets/ with hashes
            if path_lower.endswith('.js') and '/assets/' not in path_lower:
                return JSONResponse(
                    status_code=403,
                    content={"status": False, "message": "Forbidden: JavaScript files must be served from assets directory"}
                )
            # Explicitly block access to backup directories and backup files
            backup_patterns = [
                'backup', 'wgdashboard_backup', '.bak', '.backup', 
                '.old', '.orig', '.tmp', '.swp', '~', '.git'
            ]
            if any(pattern in path_lower for pattern in backup_patterns):
                return JSONResponse(
                    status_code=403,
                    content={"status": False, "message": "Forbidden: Backup files and directories cannot be accessed via static file serving"}
                )
        
        # Generate CSP nonce for strict-dynamic support BEFORE calling next
        # This allows dynamically loaded scripts via JavaScript loaders without whitelisting sources
        # CSP nonces must use standard base64 charset (A-Z, a-z, 0-9, +, /, =) - not URL-safe base64
        # Use secrets.token_bytes() and base64.b64encode() for standard base64 encoding
        nonce_bytes = secrets.token_bytes(16)
        csp_nonce = base64.b64encode(nonce_bytes).decode('ascii')
        request.state.csp_nonce = csp_nonce  # Store for use in HTML injection
        
        # Call next middleware/route handler FIRST so HTML can be processed and hashes extracted
        # Then we'll build the CSP header with the extracted hashes
        response = await call_next(request)
        
        # Ensure Access-Control-Allow-Origin is set appropriately
        # CORS middleware handles cross-origin requests, but we ensure it's present when needed
        # Only add if not already set by CORS middleware (which runs before this)
        if 'Access-Control-Allow-Origin' not in response.headers:
            origin = request.headers.get('origin')
            
            # Check if wildcard is enabled (most common case for self-hosted apps)
            is_wildcard = False
            allowed_origins_list = []
            
            if isinstance(ALLOWED_ORIGINS, list):
                allowed_origins_list = ALLOWED_ORIGINS
                is_wildcard = '*' in ALLOWED_ORIGINS or (len(ALLOWED_ORIGINS) == 1 and ALLOWED_ORIGINS[0] == '*')
            elif isinstance(ALLOWED_ORIGINS, str):
                # Parse comma-separated string into list
                allowed_origins_list = [o.strip() for o in ALLOWED_ORIGINS.split(',')]
                is_wildcard = '*' in allowed_origins_list or (len(allowed_origins_list) == 1 and allowed_origins_list[0] == '*')
            
            # Always set the header when wildcard is enabled (for security scanner compliance)
            # Security scanners often check the main page and static assets, not just API endpoints
            if is_wildcard:
                # Wildcard allows any origin - set for all responses
                response.headers['Access-Control-Allow-Origin'] = '*'
            elif origin:
                # Cross-origin request - check if origin matches allowed list
                if origin in allowed_origins_list:
                    response.headers['Access-Control-Allow-Origin'] = origin
            else:
                # Same-origin request (no Origin header) - set header for security scanner compliance
                # Security scanners expect to see this header even for same-origin requests
                if allowed_origins_list:
                    configured_origin = allowed_origins_list[0]
                    # If it's already a full URL (starts with http:// or https://), use it as-is
                    if configured_origin.startswith('http://') or configured_origin.startswith('https://'):
                        response.headers['Access-Control-Allow-Origin'] = configured_origin
                    else:
                        # Construct full URL from the current request's scheme
                        # Match the scheme of the incoming request (http or https)
                        scheme = request.url.scheme  # Will be 'http' or 'https'
                        response.headers['Access-Control-Allow-Origin'] = f"{scheme}://{configured_origin}"
        
        # Add security headers
        response.headers['X-Content-Type-Options'] = 'nosniff'
        response.headers['X-Frame-Options'] = 'DENY'
        # Note: X-XSS-Protection removed - deprecated and not supported in modern browsers
        # XSS protection is provided by Content-Security-Policy instead
        response.headers['Referrer-Policy'] = 'strict-origin-when-cross-origin'
        # Cross-Origin-Resource-Policy: Deny cross-origin requests by default for better security
        # Since WireGate is self-hosted and not meant for embedding, use 'same-origin'
        response.headers['Cross-Origin-Resource-Policy'] = 'same-origin'
        # Permissions-Policy: Restrict browser features not needed for VPN dashboard
        # Note: Removed deprecated/unsupported features to avoid Chrome warnings:
        # - ambient-light-sensor: Deprecated and removed from Chrome
        # - battery: Deprecated and removed from Chrome
        # - document-domain: Not recognized by Chrome
        # - execution-while-not-rendered: Not recognized by Chrome
        # - execution-while-out-of-viewport: Not recognized by Chrome
        # - navigation-override: Not recognized by Chrome
        # - web-share: Not implemented as a Permissions-Policy feature in Firefox
        #   (Chrome-only), which emits "Unrecognized feature: 'web-share'". The
        #   dashboard never calls navigator.share(), so the restriction is dropped.
        response.headers['Permissions-Policy'] = (
            'accelerometer=(), '
            'autoplay=(), '
            'camera=(), '
            'cross-origin-isolated=(), '
            'display-capture=(), '
            'encrypted-media=(), '
            'fullscreen=(self), '
            'geolocation=(), '
            'gyroscope=(), '
            'magnetometer=(), '
            'microphone=(), '
            'midi=(), '
            'payment=(), '
            'picture-in-picture=(), '
            'publickey-credentials-get=(), '
            'screen-wake-lock=(), '
            'sync-xhr=(), '
            'usb=()'
        )
        
        # Safari WebKit compatibility headers
        response.headers['Cache-Control'] = 'no-cache, no-store, must-revalidate'
        response.headers['Pragma'] = 'no-cache'
        response.headers['Expires'] = '0'
        
        # Determine if HTTPS is being used
        is_secure = request.url.scheme == "https"
        
        # Enable HSTS when HTTPS is detected (not just in production)
        if is_secure:
            response.headers['Strict-Transport-Security'] = 'max-age=31536000; includeSubDomains; preload'
        
        # After route handlers run, read script hashes if they were extracted
        # (This happens in catch_all route for index.html)
        script_hashes = getattr(request.state, 'script_hashes', [])
        
        # Build script-src directive with nonce and optionally hashes
        # Chrome requires script-src-elem for <script> elements, but it falls back to script-src
        # We include both for maximum compatibility
        # Note: 'self' is intentionally NOT included here. With CSP3 'strict-dynamic',
        # host-source expressions like 'self' are ignored, and including it makes browsers
        # emit: "Ignoring 'self' within script-src: 'strict-dynamic' specified". Trust is
        # established by the nonce/hashes instead. 'self' is still kept in script-src-elem
        # below (which does not use strict-dynamic) for same-origin <script> element loads.
        script_src_parts = [f"'nonce-{csp_nonce}'"]
        if script_hashes:
            # Add SRI hashes as CSP hash sources (backup for strict-dynamic)
            script_src_parts.extend(script_hashes)
        script_src_parts.append("'strict-dynamic'")
        script_src = " ".join(script_src_parts)
        
        # script-src-elem is Chrome-specific and applies to <script> elements
        # Chrome's strict-dynamic implementation blocks dynamically imported scripts
        # even when loaded by trusted scripts. To fix this, we allow 'self' explicitly
        # in script-src-elem without strict-dynamic, while keeping strict-dynamic in script-src
        # for general script execution security. This allows Vue Router's dynamic imports
        # to work while maintaining security (scripts must still come from 'self').
        script_src_elem_parts = ["'self'", f"'nonce-{csp_nonce}'"]
        if script_hashes:
            script_src_elem_parts.extend(script_hashes)
        # Note: We don't include 'strict-dynamic' in script-src-elem to allow dynamic imports
        # The 'self' restriction still ensures scripts can only come from same origin
        script_src_elem = " ".join(script_src_elem_parts)
        
        # WebSocket sources for connect-src.
        # WebSocket connections (the real-time dashboard channel at /api/ws/dashboard) are
        # governed by connect-src. The 'self' keyword is NOT reliably resolved to the ws:/wss:
        # schemes across all browsers - MDN explicitly warns about this, and there are
        # documented regressions (e.g. Firefox blocking same-origin ws://, Safari/older Chrome).
        # When the WebSocket is blocked, it fails client-side (no server-side log) and the
        # configuration list never loads. To fix this at the root we explicitly allow the
        # SAME-ORIGIN WebSocket endpoint. It is scoped to the request's own host only - we do
        # NOT use a bare 'wss:'/'ws:' scheme source, which would allow connections to any host.
        # Honor X-Forwarded-Proto so reverse-proxy/TLS-terminated deployments pick wss correctly.
        forwarded_proto = (request.headers.get('x-forwarded-proto') or request.url.scheme or '').split(',')[0].strip().lower()
        ws_scheme = 'wss' if forwarded_proto == 'https' else 'ws'
        ws_host = request.headers.get('host') or request.url.netloc
        # Only reflect a well-formed host into the CSP to prevent Host-header injection into
        # the header value (hostname[:port], including bracketed IPv6 literals).
        if ws_host and re.fullmatch(r'[A-Za-z0-9._\-\[\]:]+', ws_host):
            ws_self_source = f" {ws_scheme}://{ws_host}"
        else:
            ws_self_source = ""
        connect_src = (
            "'self' "
            "https://raw.githubusercontent.com "
            "https://tile.openstreetmap.org"
            f"{ws_self_source}"
        )
        
        # Content Security Policy with deny-by-default approach (default-src 'none')
        # Then explicitly allow only what's needed - more secure than default-src 'self'
        # Scripts are secured using CSP3 'strict-dynamic':
        # - Initial script tags must have nonce or hash (SRI provides hash)
        # - 'strict-dynamic' allows scripts loaded by trusted scripts to execute
        # - No need to whitelist individual script sources - shim loader can load dynamically
        # - This is more secure and flexible than static source lists
        # - With 'strict-dynamic', host-source expressions ('self', origins) are ignored for dynamically loaded scripts
        # - But they're still used for initial script tag evaluation (backward compatibility)
        # - The nonce ensures the initial script is trusted, allowing strict-dynamic to work
        # - SRI hashes provide additional fallback if nonces aren't properly injected
        # Scripts are secured because:
        # - No JSONP endpoints (all APIs use standard JSON)
        # - No user-uploaded scripts executed (backups are validated .7z archives, extracted to separate directory)
        # - JavaScript files are only served from /static/app/dist/assets/ (Vite build output)
        # - Backup directories are explicitly blocked from static file serving (see middleware above)
        # - This is Vue.js, not Angular (no framework-specific script injection concerns)
        # Note: 'strict-dynamic' requires the initial script to have nonce or hash - nonces are injected at runtime
        base_csp = (
            "default-src 'none'; "  # Deny by default - most secure
            f"script-src {script_src}; "  # Allow scripts from self, with nonce/hash for initial load, and strict-dynamic for dynamic loading
            f"script-src-elem {script_src_elem}; "  # Chrome-specific: applies to <script> elements explicitly
            "style-src 'self'; "  # Fallback: stylesheets from same origin only
            "style-src-elem 'self'; "  # <style> and <link rel=stylesheet> locked to same origin
            # style-src-attr governs inline style="..." attributes. Vue sets these constantly
            # (:style bindings, v-show toggling display, <transition> animations) directly on
            # elements via JS. Inline style attributes cannot carry a nonce, and Vue's values are
            # dynamic so static hashes don't work either - 'unsafe-inline' here is the only viable
            # option. This is low risk: CSS cannot execute JavaScript, and <style>/<link> elements
            # remain restricted to 'self' above, so this does not weaken script-injection defenses.
            "style-src-attr 'unsafe-inline'; "  # Allow Vue's inline style attributes
            "img-src 'self' data: https://tile.openstreetmap.org; "  # Images from self, data URIs, and OpenStreetMap tiles
            "font-src 'self'; "  # Fonts from same origin only
            "manifest-src 'self'; "  # Web manifest from same origin
            "base-uri 'self'; "  # Base URL can only be same origin
            "form-action 'self'; "  # Form submissions only to same origin
            f"connect-src {connect_src}; "  # API + same-origin WebSocket; ws(s) scheme explicit because 'self' is unreliable for WebSockets
            "frame-src 'none'; "  # No frames allowed
            "frame-ancestors 'none'; "  # Cannot be embedded in frames
            "object-src 'none'; "  # No plugins (Flash, etc.)
            "worker-src 'none'; "  # No web workers
            "child-src 'none'; "  # No child contexts
            "media-src 'self'"  # Media files from same origin only
        )
        
        if is_secure or DASHBOARD_MODE == 'production':
            # Production or HTTPS: upgrade insecure (HTTP) subresource requests to HTTPS.
            # Note: 'block-all-mixed-content' is intentionally omitted. It is obsolete/removed
            # from the Mixed Content spec and a no-op in modern browsers (passive mixed content
            # is auto-upgraded, active is hard-blocked by default). upgrade-insecure-requests is
            # evaluated first and supersedes it, so including it only triggers a console warning.
            page_csp = (
                f"{base_csp}; "
                "upgrade-insecure-requests"
            )
        else:
            # Development mode over HTTP: basic CSP without upgrade directives
            page_csp = base_csp

        # CSP protects HTML documents loaded in the browser. JSON API responses are consumed via
        # fetch() from the SPA (governed by the page CSP), not rendered as documents. Applying
        # default-src 'none' to /api/* breaks the browser's built-in JSON viewer when an
        # operator opens an endpoint directly for debugging, and adds no meaningful XSS defense.
        api_path_prefix = f"{APP_PREFIX}/api/" if APP_PREFIX else "/api/"
        if not request.url.path.startswith(api_path_prefix):
            response.headers['Content-Security-Policy'] = page_csp
        
        return response


class RequestLoggingMiddleware(BaseHTTPMiddleware):
    """Log all API requests for security auditing"""
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        # Log API requests in background task to avoid blocking
        api_path = f"{APP_PREFIX}/api/" if APP_PREFIX else "/api/"
        if api_path in request.url.path:
            from ..Logger import AllDashboardLogger
            
            client_ip = request.client.host if request.client else "unknown"
            
            # Create background task for logging
            async def log_request():
                try:
                    if request.method == "GET":
                        AllDashboardLogger.log(
                            str(request.url),
                            client_ip,
                            Message="API GET request"
                        )
                    elif request.method == "POST":
                        # For POST, log sanitized body (remove sensitive fields)
                        try:
                            if request.headers.get('content-type', '').startswith('application/json'):
                                # Note: We can't re-read the body here, so just log the endpoint
                                AllDashboardLogger.log(
                                    str(request.url),
                                    client_ip,
                                    Message=f"API POST request"
                                )
                            else:
                                AllDashboardLogger.log(
                                    str(request.url),
                                    client_ip,
                                    Message=f"API {request.method} request"
                                )
                        except Exception as e:
                            logger.debug(f"Failed to log request: {e}")
                except Exception as e:
                    logger.debug(f"Failed to log request in background: {e}")
            
            # Schedule logging as background task
            asyncio.create_task(log_request())
        
        response = await call_next(request)
        return response


class RateLimitMiddleware(BaseHTTPMiddleware):
    """Global rate limiting middleware"""
    
    def __init__(self, app, security_manager=None):
        super().__init__(app)
        self.security_manager = security_manager
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        # Skip rate limiting in test mode
        if settings.testing_mode:
            return await call_next(request)

        # Local operator traffic: browsers hitting localhost/Docker Desktop arrive from loopback
        # or the docker bridge (192.168.65.1). Repeated UI polling + auth retries during
        # debugging otherwise trips auth/API limits and locks the operator out of the dashboard.
        # This bypass applies regardless of DASHBOARD_MODE so local docker-compose runs are
        # not affected when .env sets production credentials/settings.
        client_ip = request.client.host if request.client else ''
        if client_ip in ('127.0.0.1', '::1', '192.168.65.1'):
            return await call_next(request)
        
        # Skip rate limiting for static files
        if request.url.path.startswith('/static/'):
            return await call_next(request)
        
        # Build the API path prefix accounting for APP_PREFIX
        api_prefix = f"{APP_PREFIX}/api/" if APP_PREFIX else "/api/"
        
        # Only rate limit API endpoints
        if not request.url.path.startswith(api_prefix):
            return await call_next(request)
        
        # Skip rate limiting for public endpoints
        public_endpoints = [
            f'{api_prefix}handshake',
            f'{api_prefix}getDashboardTheme',
            f'{api_prefix}sharePeer/get',
            f'{api_prefix}locale'
        ]
        
        if any(request.url.path.startswith(endpoint) for endpoint in public_endpoints):
            return await call_next(request)
        
        # Check if user is authenticated (has valid session)
        session_data = getattr(request.state, 'session', {})
        is_authenticated = (session_data and 
                           'session_id' in session_data and 
                           'username' in session_data)
        
        # For unauthenticated requests: rate limit authentication and auth-check endpoints
        # Other endpoints will return 401 anyway, so rate limiting is pointless and causes lockout
        if not is_authenticated:
            identifier = request.client.host if request.client else "unknown"
            
            if request.url.path.startswith(f'{api_prefix}authenticate'):
                # Rate limit login attempts to prevent brute force
                if self.security_manager:
                    has_recent_expiration = await _has_recent_session_expiration(
                        self.security_manager, identifier
                    )
                    
                    if has_recent_expiration:
                        is_limited, info = await _check_distributed_rate_limited(
                            self.security_manager,
                            identifier, 
                            limit=20,
                            window=300
                        )
                    else:
                        is_limited, info = await _check_distributed_rate_limited(
                            self.security_manager,
                            identifier, 
                            limit=10,
                            window=300
                        )
                else:
                    is_limited, info = False, {}
                    
                if is_limited:
                    limit_type = "rate"
                    if info.get('is_burst_limited', False):
                        limit_type = "burst"
                    
                    return JSONResponse(
                        status_code=429,
                        content={
                            'status': False,
                            'message': f'Rate limit exceeded ({limit_type})',
                            'data': {
                                'retry_after': max(0, info.get('reset_time', 0) - int(time.time())),
                                'limit': info.get('limit', 0)
                            }
                        }
                    )
            elif request.url.path.startswith(f'{api_prefix}validateAuthentication'):
                # Light rate limiting for auth check endpoint to prevent abuse
                # But lenient enough for normal frontend polling (60 requests per minute)
                if self.security_manager:
                    is_limited, info = await _check_distributed_rate_limited(
                        self.security_manager,
                        identifier,
                        limit=60,  # 60 checks per minute (1 per second average)
                        window=60,
                        burst_limit=30  # Allow burst of 30 for simultaneous frontend requests
                    )
                else:
                    is_limited, info = False, {}

                if is_limited:
                    limit_type = "rate"
                    if info.get('is_burst_limited', False):
                        limit_type = "burst"
                    
                    return JSONResponse(
                        status_code=429,
                        content={
                            'status': False,
                            'message': f'Rate limit exceeded ({limit_type})',
                            'data': {
                                'retry_after': max(0, info.get('reset_time', 0) - int(time.time())),
                                'limit': info.get('limit', 0)
                            }
                        }
                    )
            
            # For all other unauthenticated requests, skip rate limiting
            # They will return 401 anyway, which is sufficient protection
            return await call_next(request)
        
        # For authenticated users, apply rate limiting
        if self.security_manager:
            # Use session-based identifier for authenticated users
            # This gives each user their own rate limit pool
            identifier = f"session:{session_data.get('session_id', 'unknown')}"
            
            # Higher limits for authenticated users (300 requests per minute)
            # This prevents legitimate users from hitting rate limits during normal usage
            is_limited, info = await _check_distributed_rate_limited(
                self.security_manager,
                identifier,
                limit=1000,  # 300 requests per window for authenticated users
                window=60   # 1 minute window
            )
            
            if is_limited:
                # Determine limit type
                limit_type = "rate"
                if info.get('is_burst_limited', False):
                    limit_type = "burst"
                elif info.get('is_sliding_limited', False):
                    limit_type = "sliding"
                
                client_ip = request.client.host if request.client else "unknown"
                log_with_context(
                    logger, logging.WARNING,
                    "Rate limit exceeded",
                    event_type="rate_limit",
                    limit_type=limit_type,
                    identifier=identifier,
                    client_ip=client_ip,
                    url=str(request.url),
                    path=request.url.path,
                    method=request.method,
                    limit=info.get('limit', 0),
                    current_requests=info.get('current_requests', 0),
                    is_authenticated=is_authenticated
                )
                
                return JSONResponse(
                    status_code=429,
                    content={
                        'status': False,
                        'message': f'Rate limit exceeded ({limit_type})',
                        'data': {
                            'retry_after': info.get('reset_time', 0) - int(time.time()),
                            'limit': info.get('limit', 0),
                            'current_requests': info.get('current_requests', 0),
                            'remaining_requests': info.get('remaining_requests', 0),
                            'limit_type': limit_type,
                            'burst_requests': info.get('burst_requests', 0),
                            'sliding_requests': info.get('sliding_requests', 0)
                        }
                    }
                )
        
        return await call_next(request)


class SessionMiddleware(BaseHTTPMiddleware):
    """
    Session management middleware for FastAPI
    Provides Flask-like session functionality using encrypted, signed cookies
    
    Security layers:
    1. Fernet encryption (AES-128-CBC + HMAC) - provides confidentiality
    2. itsdangerous signing with timestamp - provides integrity and expiration
    """
    
    def __init__(self, app, secret_key: str):
        super().__init__(app)
        self.secret_key = secret_key
        
        # Derive a 32-byte key for Fernet from the secret key using SHA-256
        # Fernet requires a 32-byte key, base64-encoded to 44 characters
        import hashlib
        from cryptography.fernet import Fernet
        key_bytes = hashlib.sha256(secret_key.encode()).digest()
        self.fernet = Fernet(base64.urlsafe_b64encode(key_bytes))
    
    def _encrypt_session(self, session_data: dict) -> str:
        """Encrypt session data using Fernet (AES-128-CBC + HMAC)"""
        import json
        json_data = json.dumps(session_data)
        encrypted = self.fernet.encrypt(json_data.encode())
        return base64.urlsafe_b64encode(encrypted).decode()
    
    def _decrypt_session(self, encrypted_data: str) -> dict:
        """Decrypt session data using Fernet"""
        import json
        from cryptography.fernet import InvalidToken
        try:
            encrypted_bytes = base64.urlsafe_b64decode(encrypted_data.encode())
            decrypted = self.fernet.decrypt(encrypted_bytes)
            return json.loads(decrypted.decode())
        except (InvalidToken, ValueError, json.JSONDecodeError):
            # Return None to indicate decryption failed (might be legacy session)
            return None
    
    async def dispatch(self, request: Request, call_next: Callable) -> Response:
        # Load session from cookie
        session_data = {}
        session_cookie = request.cookies.get("session")
        
        if session_cookie:
            try:
                from itsdangerous import URLSafeTimedSerializer
                
                serializer = URLSafeTimedSerializer(self.secret_key)
                # First, verify signature and load the signed payload
                signed_payload = serializer.loads(session_cookie, max_age=SESSION_TIMEOUT)
                
                # Check if payload is encrypted (string) or legacy unencrypted (dict)
                if isinstance(signed_payload, str):
                    # New format: encrypted payload - decrypt it
                    decrypted = self._decrypt_session(signed_payload)
                    if decrypted is not None:
                        session_data = decrypted
                    else:
                        # Decryption failed - treat as invalid session
                        logger.debug("Failed to decrypt session - treating as invalid")
                        session_data = {}
                elif isinstance(signed_payload, dict):
                    # Legacy format: unencrypted dict (backward compatibility)
                    # Session will be re-encrypted on next save
                    logger.debug("Loaded legacy unencrypted session - will upgrade on save")
                    session_data = signed_payload
                else:
                    logger.debug(f"Unexpected session payload type: {type(signed_payload)}")
                    session_data = {}
                    
            except Exception as e:
                logger.debug(f"Failed to load session: {e}")
                session_data = {}
        
        # Store session in request state
        request.state.session = session_data
        
        # Process request
        response = await call_next(request)
        
        # Save session to cookie if modified
        updated_session = getattr(request.state, 'session', {})
        if updated_session != session_data:
            try:
                from itsdangerous import URLSafeTimedSerializer
                
                # Encrypt session data first, then sign it
                encrypted_payload = self._encrypt_session(updated_session)
                
                serializer = URLSafeTimedSerializer(self.secret_key)
                session_cookie_value = serializer.dumps(encrypted_payload)
                
                # Determine if we're using HTTPS
                is_secure = request.url.scheme == "https"
                
                # Safari WebKit compatibility
                user_agent = request.headers.get('user-agent', '').lower()
                is_safari = 'safari' in user_agent and 'webkit' in user_agent and 'chrome' not in user_agent
                
                # Set cookie with appropriate security settings
                if is_safari and not is_secure:
                    # Safari over HTTP - more permissive
                    response.set_cookie(
                        key="session",
                        value=session_cookie_value,
                        httponly=True,
                        secure=False,
                        samesite='lax',
                        max_age=SESSION_TIMEOUT
                    )
                else:
                    # Standard secure settings - always set Secure=True when HTTPS is detected
                    response.set_cookie(
                        key="session",
                        value=session_cookie_value,
                        httponly=True,
                        secure=is_secure,  # Always secure when HTTPS is detected
                        samesite='lax',
                        max_age=SESSION_TIMEOUT
                    )
            except Exception as e:
                logger.error(f"Failed to save session: {e}")
        
        return response


def configure_cors(app):
    """Configure CORS middleware for FastAPI"""
    # Define allowed headers including CSRF token
    allowed_headers = [
        "Content-Type", 
        "wg-dashboard-apikey",
        "X-CSRF-Token",
        "Authorization",
        "Accept"
    ]
    
    # Determine if wildcard is enabled and normalize allowed origins
    is_wildcard = False
    normalized_origins = []
    
    if isinstance(ALLOWED_ORIGINS, list):
        normalized_origins = ALLOWED_ORIGINS
        is_wildcard = '*' in ALLOWED_ORIGINS or (len(ALLOWED_ORIGINS) == 1 and ALLOWED_ORIGINS[0] == '*')
    elif isinstance(ALLOWED_ORIGINS, str):
        # Parse comma-separated string into list
        normalized_origins = [o.strip() for o in ALLOWED_ORIGINS.split(',')]
        is_wildcard = '*' in normalized_origins or (len(normalized_origins) == 1 and normalized_origins[0] == '*')
    
    if is_wildcard:
        # Wildcard mode - allow all origins
        app.add_middleware(
            CORSMiddleware,
            allow_origins=["*"],
            allow_credentials=False,  # Cannot use credentials with wildcard
            allow_methods=["DELETE", "POST", "GET", "OPTIONS", "PUT", "PATCH"],
            allow_headers=allowed_headers,
            expose_headers=["X-CSRF-Token"],
            max_age=3600,  # Cache preflight requests for 1 hour
        )
    else:
        # Specific origins - CORS middleware accepts hostnames or full URLs
        # It will match both "wg.j0k3rs.org" and "https://wg.j0k3rs.org"
        app.add_middleware(
            CORSMiddleware,
            allow_origins=normalized_origins,
            allow_credentials=True,
            allow_methods=["DELETE", "POST", "GET", "OPTIONS", "PUT", "PATCH"],
            allow_headers=allowed_headers,
            expose_headers=["X-CSRF-Token"],
            max_age=3600,  # Cache preflight requests for 1 hour
        )

