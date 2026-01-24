"""
SSL Configuration Constants for WireGate Server.

This module provides standardized constants for SSL certificate locations,
filenames, and environment variables used across the WireGate codebase.

Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
Under MIT License
"""

from pathlib import Path
from typing import List

# =============================================================================
# Standard SSL Certificate Directory Locations (Priority Order)
# =============================================================================
# These directories are searched in order when looking for certificates.
# The first location containing both cert.pem and key.pem is used.

SSL_LOCATIONS: List[Path] = [
    Path('/WireGate/SSL_CERT'),      # Docker container mount point
    Path('./SSL_CERT'),               # Local development directory
    Path('./configs/ssl'),            # Alternative config directory
    Path('/etc/ssl/wiregate'),        # System-wide installation
]

# =============================================================================
# Standard Certificate Filenames
# =============================================================================

SSL_CERT_FILENAME = 'cert.pem'
SSL_KEY_FILENAME = 'key.pem'

# =============================================================================
# Environment Variable Names
# =============================================================================

# Optional environment variables for custom certificate paths
ENV_SSL_CERTFILE = 'SSL_CERTFILE'
ENV_SSL_KEYFILE = 'SSL_KEYFILE'

# =============================================================================
# Default Paths (for documentation and fallback)
# =============================================================================

DEFAULT_SSL_DIR = Path('/WireGate/SSL_CERT')
DEFAULT_CERT_PATH = DEFAULT_SSL_DIR / SSL_CERT_FILENAME
DEFAULT_KEY_PATH = DEFAULT_SSL_DIR / SSL_KEY_FILENAME

# =============================================================================
# WgTcpTunnel Certificate Directory (for auto-generated tunnel certs)
# =============================================================================
# Use /WireGate/SSL_CERT/wgtcptunnel to ensure wiregate user has write access

WGTCPTUNNEL_CERTS_DIR = Path('/WireGate/SSL_CERT/wgtcptunnel')

