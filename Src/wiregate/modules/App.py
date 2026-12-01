"""
FastAPI Application for Wiregate
Main FastAPI app with lifespan events for background threads
"""
import asyncio
import logging
import secrets
from contextlib import asynccontextmanager
from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse, FileResponse
from fastapi.staticfiles import StaticFiles
import os

from .Config.Settings import settings

logger = logging.getLogger(__name__)


def _resolve_alembic_paths():
    """Locate the Alembic migration scripts and (optional) alembic.ini.

    Resolution must work in two very different layouts:

    * Development / plain Python: scripts live next to this package at
      ``<pkg>/migrations`` and ``alembic.ini`` sits in the source root.
    * Production: the app is a Nuitka/PyInstaller onefile binary running with
      CWD ``/WireGate``. Migration scripts are loaded by Alembic from the
      filesystem (not imported), so they are shipped as plain files into
      ``/WireGate/migrations`` with ``/WireGate/alembic.ini`` alongside.

    Environment overrides (``WIREGATE_MIGRATIONS_DIR`` / ``WIREGATE_ALEMBIC_INI``)
    take precedence. Returns ``(script_location, ini_path_or_None)``;
    ``script_location`` is ``None`` if no migrations directory is found.
    """
    pkg_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # .../wiregate
    src_dir = os.path.dirname(pkg_dir)
    cwd = os.getcwd()

    migrations_override = settings.wiregate_migrations_dir or None
    script_candidates = [
        migrations_override,
        os.path.join(cwd, "migrations"),            # production image: /WireGate/migrations
        os.path.join(pkg_dir, "migrations"),        # dev: Src/wiregate/migrations
        os.path.join(cwd, "wiregate", "migrations"),
    ]
    script_location = next(
        (p for p in script_candidates if p and os.path.isdir(p)), None
    )

    alembic_override = settings.wiregate_alembic_ini or None
    ini_candidates = [
        alembic_override,
        os.path.join(cwd, "alembic.ini"),           # production image: /WireGate/alembic.ini
        os.path.join(src_dir, "alembic.ini"),       # dev: Src/alembic.ini
    ]
    ini_path = next((p for p in ini_candidates if p and os.path.isfile(p)), None)

    return script_location, ini_path


def _run_alembic_upgrade_head() -> None:
    """Apply Alembic migrations (fixed/global table schema) up to head.

    Alembic is synchronous, so this is invoked from the async lifespan via a
    thread executor. The target database (SQLite vs PostgreSQL) is selected
    inside migrations/env.py from wiregate.modules.Config.
    """
    from alembic import command
    from alembic.config import Config

    script_location, ini_path = _resolve_alembic_paths()
    if not script_location:
        raise RuntimeError(
            "Alembic migrations directory not found (looked for WIREGATE_MIGRATIONS_DIR, "
            "<cwd>/migrations, <package>/migrations)"
        )

    cfg = Config(ini_path) if ini_path else Config()
    cfg.set_main_option("script_location", script_location)
    command.upgrade(cfg, "head")

# Import only what we need for background threads (no Flask app needed)
# Lazy import for PyInstaller compatibility - import when needed
def _get_dashboard_functions():
    """Get dashboard functions with fallback for PyInstaller"""
    try:
        from wiregate.dashboard import startThreads, stopThreads
        return startThreads, stopThreads
    except ImportError:
        try:
            from ..dashboard import startThreads, stopThreads
            return startThreads, stopThreads
        except ImportError:
            # Stub functions if module not available
            logger.warning("Dashboard module not available, using stubs")
            async def startThreads():
                pass
            async def stopThreads():
                pass
            return startThreads, stopThreads

# Import functions lazily
startThreads, stopThreads = _get_dashboard_functions()

# Import security components
from .Security import (
    security_manager,
    BotProtectionMiddleware,
    CSRFProtectionMiddleware,
    SecurityHeadersMiddleware,
    RequestLoggingMiddleware,
    RateLimitMiddleware,
    SessionMiddleware,
    configure_cors
)

# Import core modules
from .Core import InitWireguardConfigurationsList, InitRateLimits, InitTlsPipeServers, StopAllTlsPipeServers, InitCloudflareTunnels, StopCloudflared
from .Config import wgd_app_prefix as APP_PREFIX
from .Config import DASHBOARD_MODE
from .DataBase import check_and_migrate_sqlite_databases


@asynccontextmanager
async def lifespan(app: FastAPI):
    """
    FastAPI lifespan context manager
    Handles startup and shutdown events for background threads
    """
    logger.info("FastAPI application starting up...")
    
    try:
        # Reclaim paths entrypoint.sh already fixed — wg-quick/awg-quick and bind
        # mounts can reset ownership before Python reads configs or Amnezia paths.
        from .Security.SecureCommand import async_fix_runtime_permissions
        perm_result = await async_fix_runtime_permissions()
        if perm_result.get('success'):
            logger.info("✓ Runtime permissions reclaimed")
        else:
            logger.warning(
                "Failed to reclaim runtime permissions: %s",
                perm_result.get('error', perm_result.get('stderr', 'unknown')),
            )

        # Alembic runs from wiregate.py before uvicorn binds (see wiregate.py).
        from .Security.StartupValidation import validate_startup_config
        validation_valid, validation_report = await validate_startup_config()
        
        if not validation_valid:
            logger.error("Startup validation failed with critical issues:")
            for issue in validation_report.get('issues', []):
                if issue.get('severity') == 'critical':
                    logger.error(f"  - {issue.get('component')}: {issue.get('message')}")
            # Continue startup but log the issues
            logger.warning("Continuing startup despite validation issues - some features may not work")
        else:
            logger.info("✓ Startup validation passed")
        
        # Initialize async database manager
        from .DataBase.Accessors import init_db
        await init_db()
        logger.info("✓ Async database manager initialized")
        
        # Initialize deferred async components (ShareLinks, APIKeys)
        try:
            from .Share.ShareLink import AllPeerShareLinks
            await AllPeerShareLinks.ensure_initialized()
            logger.info("✓ PeerShareLinks initialized")
        except Exception as e:
            logger.warning(f"Failed to initialize PeerShareLinks: {e}")
        
        try:
            from .Config.DashboardConfig import DashboardConfig
            await DashboardConfig._api_key_manager.ensure_initialized()
            logger.info("✓ APIKeyManager initialized")
        except Exception as e:
            logger.warning(f"Failed to initialize APIKeyManager: {e}")
        
        # Database migration check (only in scale mode)
        from .Config import DASHBOARD_TYPE
        if DASHBOARD_TYPE.lower() == 'scale':
            logger.info("Checking for SQLite databases to migrate...")
            if check_and_migrate_sqlite_databases():
                logger.info("✓ SQLite databases migrated to PostgreSQL + Redis")
            else:
                logger.info("✓ No SQLite databases found to migrate")
        else:
            logger.info(f"✓ Using SQLite database (simple mode: DASHBOARD_TYPE={DASHBOARD_TYPE})")
        
        # Initialize WireGuard configurations
        await InitWireguardConfigurationsList(startup=True)
        await InitRateLimits()
        
        # Auto-start TLS pipe servers for configurations with TLS-enabled peers
        await InitTlsPipeServers()

        # Auto-start Cloudflare tunnels (cloudflared) for configured routes
        await InitCloudflareTunnels()
        
        # Start background threads
        await startThreads()
        logger.info("✓ Background threads started")

        from .CORE.WorkerCoordination import init_worker_coordination
        if await init_worker_coordination():
            logger.info("✓ Cross-worker Redis pub/sub coordination active")
        
        yield  # Application is running
        
    finally:
        # Shutdown: stop cross-worker coordination and async tasks
        logger.info("FastAPI application shutting down...")
        try:
            from .CORE.WorkerCoordination import shutdown_worker_coordination
            await shutdown_worker_coordination()
        except Exception as e:
            logger.error(f"Error stopping worker coordination: {e}")
        try:
            await stopThreads()
            logger.info("✓ Background tasks and thread pools stopped")
        except Exception as e:
            logger.error(f"Error stopping background tasks: {e}")
        
        # Stop all TLS pipe servers
        try:
            await StopAllTlsPipeServers()
            logger.info("✓ TLS pipe servers stopped")
        except Exception as e:
            logger.error(f"Error stopping TLS pipe servers: {e}")

        # Stop managed cloudflared (Cloudflare tunnels)
        try:
            await StopCloudflared()
            logger.info("✓ Cloudflare tunnels stopped")
        except Exception as e:
            logger.error(f"Error stopping Cloudflare tunnels: {e}")
        
        # Close async database connections
        try:
            from .DataBase.Accessors import get_db
            async_db = await get_db()
            if hasattr(async_db, 'close_connections'):
                await async_db.close_connections()
            logger.info("✓ Async database connections closed")
        except Exception as e:
            logger.error(f"Error closing async database connections: {e}")


# Create FastAPI application
fastapi_app = FastAPI(
    title="Wiregate Dashboard API",
    description="WireGuard VPN Management Dashboard with FastAPI",
    version="2.0.0",
    lifespan=lifespan,
    docs_url="/api/docs" if DASHBOARD_MODE == 'development' else None,
    redoc_url="/api/redoc" if DASHBOARD_MODE == 'development' else None,
    openapi_url="/api/openapi.json" if DASHBOARD_MODE == 'development' else None
)

def _load_or_create_session_secret() -> str:
    """Return a STABLE session signing/encryption secret.

    Session cookies are encrypted + signed with this key (see SessionMiddleware).
    If the key changes between restarts, every previously issued cookie becomes
    undecryptable and users are silently logged out (HTTP 401 on every request).
    A freshly-generated-per-process key also breaks multi-worker deployments,
    since each worker would sign with a different key.

    Resolution order (first match wins):
      1. ``SESSION_SECRET_KEY`` env var - lets operators pin the key explicitly
         (recommended for HA / multi-replica deployments behind a load balancer).
      2. A persisted key file in the DB volume - generated once with a strong
         random value and reused on subsequent starts.
      3. Ephemeral in-memory key - last-resort fallback if the file is unwritable
         (logs a warning; sessions will not survive a restart in this case).
    """
    env_secret = os.getenv("SESSION_SECRET_KEY", "").strip()
    if env_secret:
        logger.info("Using session secret from SESSION_SECRET_KEY environment variable")
        return env_secret

    secret_path = os.path.join(settings.db_path, ".session_secret")

    # Reuse an existing persisted key.
    try:
        if os.path.isfile(secret_path):
            with open(secret_path, "r", encoding="utf-8") as fh:
                existing = fh.read().strip()
            if existing:
                return existing
    except OSError as exc:
        logger.warning("Could not read persisted session secret (%s); will regenerate", exc)

    # Generate and persist a new key (owner-only permissions).
    new_secret = secrets.token_urlsafe(64)
    try:
        os.makedirs(settings.db_path, exist_ok=True)
        try:
            fd = os.open(secret_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except FileExistsError:
            # Another worker won the race - adopt its key for consistency.
            with open(secret_path, "r", encoding="utf-8") as fh:
                existing = fh.read().strip()
            if existing:
                return existing
            fd = os.open(secret_path, os.O_WRONLY | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(new_secret)
        logger.info("Generated and persisted a new session secret at %s", secret_path)
    except OSError as exc:
        logger.warning(
            "Could not persist session secret to %s (%s); "
            "sessions will be invalidated on restart",
            secret_path, exc,
        )
    return new_secret


# Secret key for session middleware - persisted so sessions survive restarts.
SESSION_SECRET_KEY = _load_or_create_session_secret()

# Add middleware in reverse order (last added = first executed)
# See Docs/ARCHITECTURE.md for detailed middleware execution order documentation
# 1. Bot protection (block AI bots and scrapers)
fastapi_app.add_middleware(BotProtectionMiddleware)
# 2. CSRF protection (validates CSRF tokens for state-changing methods)
fastapi_app.add_middleware(CSRFProtectionMiddleware)
# 3. Security headers (outermost)
fastapi_app.add_middleware(SecurityHeadersMiddleware)

# 4. Request logging
fastapi_app.add_middleware(RequestLoggingMiddleware)

# 5. Rate limiting (before authentication)
fastapi_app.add_middleware(RateLimitMiddleware, security_manager=security_manager)

# 6. Session management
fastapi_app.add_middleware(SessionMiddleware, secret_key=SESSION_SECRET_KEY)

# 7. CORS (must be last middleware added = first executed)
configure_cors(fastapi_app)


# Exception handlers
@fastapi_app.exception_handler(404)
async def not_found_handler(request: Request, exc):
    """Handle 404 errors - serve Vue.js SPA for non-API routes"""
    if request.url.path.startswith(f'{APP_PREFIX}/api'):
        return JSONResponse(
            status_code=404,
            content={
                "status": False,
                "message": "API endpoint not found",
                "data": None,
                "error": "404 Not Found"
            }
        )
    
    # For non-API requests, serve the frontend (let Vue router handle 404)
    return FileResponse(os.path.abspath("./static/app/dist/index.html"))


@fastapi_app.exception_handler(500)
async def internal_error_handler(request: Request, exc):
    """Handle 500 errors"""
    # Log detailed error server-side only
    logger.error(f"Internal server error: {exc}", exc_info=True)
    
    if request.url.path.startswith(f'{APP_PREFIX}/api'):
        # Production: generic error message, no path disclosure
        error_message = "Internal server error"
        error_detail = "500 Internal Server Error"
        
        # Development: include error details for debugging
        if DASHBOARD_MODE == 'development':
            error_detail = str(exc)
        
        return JSONResponse(
            status_code=500,
            content={
                "status": False,
                "message": error_message,
                "data": None,
                "error": error_detail
            }
        )
    
    return FileResponse(os.path.abspath("./static/app/dist/index.html"))


@fastapi_app.exception_handler(Exception)
async def general_exception_handler(request: Request, exc: Exception):
    """Handle all unhandled exceptions"""
    # Log detailed error server-side only (includes full traceback)
    logger.error(f"Unhandled exception: {exc}", exc_info=True)
    
    if request.url.path.startswith(f'{APP_PREFIX}/api'):
        # Production: generic error, no path or stack trace disclosure
        error_message = "An unexpected error occurred"
        error_detail = "Internal Server Error"
        
        # Development: include error details for debugging
        if DASHBOARD_MODE == 'development':
            error_detail = str(exc)
            # In development, also log the traceback
            import traceback
            logger.debug(f"Exception traceback:\n{traceback.format_exc()}")
        
        return JSONResponse(
            status_code=500,
            content={
                "status": False,
                "message": error_message,
                "data": None,
                "error": error_detail
            }
        )
    
    return FileResponse(os.path.abspath("./static/app/dist/index.html"))


# Import and register FastAPI routers as they are created
from ..routes.locale_api import router as locale_router
fastapi_app.include_router(locale_router, prefix=f"{APP_PREFIX}/api", tags=["locale"])

from ..routes.data_charts_api import router as data_charts_router
fastapi_app.include_router(data_charts_router, prefix=f"{APP_PREFIX}/api", tags=["data_charts"])

from ..routes.utils_api import router as utils_router
fastapi_app.include_router(utils_router, prefix=f"{APP_PREFIX}/api", tags=["utils"])

from ..routes.peer_jobs_api import router as peer_jobs_router
fastapi_app.include_router(peer_jobs_router, prefix=f"{APP_PREFIX}/api", tags=["peer_jobs"])

from ..routes.traffic_weir_api import router as traffic_weir_router
fastapi_app.include_router(traffic_weir_router, prefix=f"{APP_PREFIX}/api", tags=["traffic_weir"])

from ..routes.email_api import router as email_router
fastapi_app.include_router(email_router, prefix=f"{APP_PREFIX}/api", tags=["email"])

from ..routes.ldap_auth_api import router as ldap_auth_router
fastapi_app.include_router(ldap_auth_router, prefix=f"{APP_PREFIX}/api", tags=["ldap_auth"])

from ..routes.database_api import router as database_router
fastapi_app.include_router(database_router, prefix=f"{APP_PREFIX}/api", tags=["database"])

from ..routes.tor_api import router as tor_router
fastapi_app.include_router(tor_router, prefix=f"{APP_PREFIX}/api", tags=["tor"])

from ..routes.snapshot_api import router as snapshot_router
fastapi_app.include_router(snapshot_router, prefix=f"{APP_PREFIX}/api", tags=["snapshot"])

from ..routes.auth_api import router as auth_router
fastapi_app.include_router(auth_router, prefix=f"{APP_PREFIX}/api", tags=["auth"])

from ..routes.core_api import router as main_api_router
fastapi_app.include_router(main_api_router, prefix=f"{APP_PREFIX}/api", tags=["main"])

from ..routes.cps_adaptation_api import router as cps_adaptation_router
from ..routes.cps_patterns_api import router as cps_patterns_router
fastapi_app.include_router(cps_adaptation_router, prefix=f"{APP_PREFIX}/api", tags=["cps_adaptation"])
fastapi_app.include_router(cps_patterns_router, prefix=f"{APP_PREFIX}/api", tags=["cps_patterns"])

from ..routes.health_api import router as health_router
fastapi_app.include_router(health_router, prefix=f"{APP_PREFIX}/api", tags=["health"])

from ..routes.metrics_api import router as metrics_router
fastapi_app.include_router(metrics_router, prefix=f"{APP_PREFIX}/api", tags=["metrics"])

from ..routes.mesh_api import router as mesh_router
fastapi_app.include_router(mesh_router, prefix=f"{APP_PREFIX}/api", tags=["mesh"])

# All Flask blueprints have been migrated to FastAPI routers!
logger.info("All FastAPI routers registered successfully")

# Mount static files FIRST (before catch-all)
try:
    fastapi_app.mount(
        "/static",
        StaticFiles(directory="./static"),
        name="static"
    )
    logger.info("Static files mounted at /static")
except Exception as e:
    logger.warning(f"Could not mount static files: {e}")

# Serve robots.txt at root level
@fastapi_app.get("/robots.txt")
async def robots_txt():
    """Serve robots.txt file"""
    robots_path = os.path.abspath("./static/app/public/robots.txt")
    if os.path.exists(robots_path):
        return FileResponse(robots_path, media_type="text/plain")
    # Return default robots.txt if file doesn't exist
    from fastapi.responses import Response as FastAPIResponse
    return FastAPIResponse(
        content="User-agent: *\nDisallow: /",
        media_type="text/plain"
    )

# Serve index.html for root and all non-API/non-static routes (Vue.js SPA routing)
@fastapi_app.get("/{full_path:path}")
async def catch_all(request: Request, full_path: str):
    """Catch-all route to serve Vue.js SPA for all non-API routes"""
    # If it's an API route that doesn't exist, let the 404 handler deal with it
    if full_path.startswith("api/"):
        from fastapi import HTTPException
        raise HTTPException(status_code=404, detail="API endpoint not found")
    
    # Get CSP nonce from request state (set by SecurityHeadersMiddleware)
    csp_nonce = getattr(request.state, 'csp_nonce', None)
    
    # Read the HTML file
    html_path = os.path.abspath("./static/app/dist/index.html")
    if os.path.exists(html_path):
        with open(html_path, 'r', encoding='utf-8') as f:
            html_content = f.read()
        
        # If we have a nonce, inject it into script tags for strict-dynamic support
        # Also extract SRI hashes from script tags for CSP hash-based fallback
        script_hashes = []
        if csp_nonce:
            import re
            # Add nonce to all script tags that don't already have one
            # Also extract integrity hashes for CSP hash-based allowlist (backup method)
            def add_nonce(match):
                script_tag = match.group(0)
                # Extract integrity hash if present (from SRI plugin)
                integrity_match = re.search(r'integrity=["\']([^"\']+)["\']', script_tag)
                if integrity_match:
                    hash_value = integrity_match.group(1)
                    # CSP uses 'sha256-', 'sha384-', or 'sha512-' format
                    # SRI plugin uses 'sha384-' - extract just the hash part
                    if hash_value.startswith('sha384-'):
                        script_hashes.append(f"'{hash_value}'")
                
                # Skip if nonce already present
                if 'nonce=' in script_tag:
                    return script_tag
                # Insert nonce attribute before closing >
                # Find the position of the closing > or />
                if script_tag.rstrip().endswith('/>'):
                    # Self-closing tag
                    return script_tag.rstrip()[:-2] + f' nonce="{csp_nonce}" />'
                else:
                    # Regular closing tag
                    # Insert nonce before the final >
                    return script_tag[:-1] + f' nonce="{csp_nonce}">'
            
            # Match all script tags (including type="module", inline scripts, etc.)
            # This pattern matches <script followed by any attributes and >
            html_content = re.sub(r'<script[^>]*>', add_nonce, html_content, flags=re.IGNORECASE)
            
            # Add meta tag with nonce for JavaScript access (useful for dynamic imports)
            # Insert it in the <head> section if it doesn't already exist
            if f'<meta name="csp-nonce"' not in html_content:
                # Try to insert after <head> tag
                head_match = re.search(r'<head[^>]*>', html_content, re.IGNORECASE)
                if head_match:
                    insert_pos = head_match.end()
                    html_content = html_content[:insert_pos] + f'\n    <meta name="csp-nonce" content="{csp_nonce}">' + html_content[insert_pos:]
            
            # Store hashes in request state for CSP header generation
            if script_hashes:
                request.state.script_hashes = script_hashes
        
        from fastapi.responses import HTMLResponse
        return HTMLResponse(content=html_content)
    
    # Fallback to FileResponse if HTML file doesn't exist
    return FileResponse(html_path)

logger.info("FastAPI application initialized - Pure FastAPI mode (Flask disabled)")
