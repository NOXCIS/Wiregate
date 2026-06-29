# Copyright(C) 2025 NOXCIS [https://github.com/NOXCIS]
#
# Licensed under the Apache License, Version 2.0 (the "License");
# you may not use this file except in compliance with the License.
# You may obtain a copy of the License at
#
#     http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing, software
# distributed under the License is distributed on an "AS IS" BASIS,
# WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
# See the License for the specific language governing permissions and
# limitations under the License.


from wiregate.modules.Config.DashboardConfig import DashboardConfig
from wiregate.modules.Config.SSLCertManager import get_ssl_certificates
from wiregate.dashboard import stopThreads
import logging
import uvicorn
import sys
import time
import argparse
import os
import signal
import atexit

# Set up logger
logger = logging.getLogger(__name__)
    

from datetime import datetime
date = datetime.today().strftime('%Y_%m_%d_%H_%M_%S')

# Global variable to track if we're shutting down
shutdown_requested = False

def signal_handler(signum, frame):
    """Handle shutdown signals gracefully"""
    global shutdown_requested
    if shutdown_requested:
        logger.critical(f"Force shutdown requested (signal {signum})")
        sys.exit(1)
    
    logger.info(f"Received signal {signum}. Initiating graceful shutdown...")
    shutdown_requested = True
    
    # Stop threads and cleanup with timeout
    try:
        stopThreads()
        logger.info("Threads stopped successfully")
    except Exception as e:
        logger.error(f"Error stopping threads: {e}")
    
    # Exit immediately after cleanup
    sys.exit(0)

def cleanup_on_exit():
    """Cleanup function called on normal exit"""
    if not shutdown_requested:
        logger.info("Normal shutdown requested")
        try:
            stopThreads()
            logger.info("Threads stopped successfully")
        except Exception as e:
            logger.error(f"Error stopping threads: {e}")

if __name__ == "__main__":
    # Set up signal handlers
    signal.signal(signal.SIGTERM, signal_handler)
    signal.signal(signal.SIGINT, signal_handler)
    signal.signal(signal.SIGQUIT, signal_handler)
    
    # Register cleanup function for normal exit
    atexit.register(cleanup_on_exit)
    
    # Add argument parser
    parser = argparse.ArgumentParser(description='Wiregate Dashboard Server')
    parser.add_argument('--workers', type=int, help='Number of worker processes')
    parser.add_argument('--threads', type=int, help='Number of threads per worker')
    parser.add_argument('--loglevel', type=str,
                       choices=['DEBUG', 'INFO', 'WARNING', 'ERROR', 'CRITICAL'],
                       help='Logging level')
    parser.add_argument('--daemon', type=bool, help='Run in daemon mode (True/False)')
    # SSL certificate arguments (optional - self-signed certs are auto-generated if not provided)
    parser.add_argument('--certfile', type=str, help='Path to SSL certificate file (optional)')
    parser.add_argument('--keyfile', type=str, help='Path to SSL private key file (optional)')
    args = parser.parse_args()
    
    # Get app configuration
    _, app_ip = DashboardConfig.GetConfig("Server", "app_ip")
    _, app_port = DashboardConfig.GetConfig("Server", "app_port")
    
    # Default options for Uvicorn
    options = {
        'host': app_ip,
        'port': int(app_port),
        'log_level': 'info',
        'access_log': True,
        'loop': 'asyncio',
        'http': 'h11',
        'lifespan': 'on',
        'timeout_keep_alive': 5,
        'timeout_graceful_shutdown': 5,  # Reduced from 30 to 5 seconds
    }
    
    # Load uvicorn configuration from environment variables
    logger.debug("Loading uvicorn configuration from environment variables")
    
    # Load workers from environment
    workers_env = os.getenv('UVICORN_WORKERS')
    if workers_env:
        try:
            options['workers'] = int(workers_env)
            logger.debug(f"Workers set from environment: {workers_env}")
        except ValueError:
            logger.warning(f"Invalid UVICORN_WORKERS value: {workers_env}")
    
    # Load log level from environment
    log_level_env = os.getenv('UVICORN_LOG_LEVEL')
    if log_level_env:
        options['log_level'] = log_level_env.lower()
        logger.debug(f"Log level set from environment: {log_level_env}")
    
    # Override with command-line arguments (highest precedence for workers/loglevel)
    if args.workers is not None:
        options['workers'] = args.workers
    if args.loglevel is not None:
        options['log_level'] = args.loglevel.lower()
    
    # Set up logging based on the chosen log level
    log_level = options['log_level'].upper()
    logging.basicConfig(
        level=log_level,
        format='%(asctime)s [%(levelname)s] %(message)s',
        datefmt='[%Y-%m-%d %H:%M:%S]'
    )
    
    # ==========================================================================
    # SSL Certificate Configuration (Always Enabled)
    # ==========================================================================
    # SSL is always enabled. Certificates are obtained in this priority order:
    # 1. CLI arguments (--certfile, --keyfile) - highest precedence
    # 2. Environment variables (SSL_CERTFILE/SSL_KEYFILE)
    # 3. Standard locations (/WireGate/SSL_CERT, ./SSL_CERT, ./configs/ssl, /etc/ssl/wiregate)
    # 4. Auto-generated self-signed certificates (fallback)
    
    cert_path, key_path = get_ssl_certificates(
        cert_path=args.certfile,
        key_path=args.keyfile
    )
    
    options['ssl_certfile'] = cert_path
    options['ssl_keyfile'] = key_path
    logger.info(f"[SSL] Starting Wiregate Dashboard with SSL on https://{app_ip}:{app_port}")
    logger.debug(f"[SSL] Certificate: {cert_path}")
    logger.debug(f"[SSL] Key: {key_path}")
    
    # Import FastAPI app; apply Alembic before uvicorn starts so migrations
    # do not contend with lifespan SQLite connections under uvicorn's loop.
    from wiregate.modules.App import _run_alembic_upgrade_head, fastapi_app as final_app

    try:
        _run_alembic_upgrade_head()
        logger.info("✓ Database schema migrations applied (alembic upgrade head)")
    except Exception as e:
        logger.error(f"Alembic migration failed: {e}; lifespan will retry/fallback")
    
    # Wiregate relies on in-memory singletons unless Redis pub/sub coordinates workers.
    _workers = options.get('workers', 1)
    if _workers and int(_workers) > 1:
        from wiregate.modules.CORE.WorkerCoordination import sync_redis_available
        if sync_redis_available():
            logger.info(
                "Multi-worker mode enabled (workers=%s) with Redis pub/sub coordination",
                _workers,
            )
        else:
            logger.warning(
                "UVICORN workers=%s requires Redis for shared state; falling back to 1 worker",
                _workers,
            )
            options['workers'] = 1

    # Start Uvicorn server
    uvicorn.run(final_app, **options)