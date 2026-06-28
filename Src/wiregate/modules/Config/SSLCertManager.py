"""
Standardized SSL Certificate Retrieval for WireGate Server.

This module provides a unified interface for locating and retrieving SSL certificates
across all WireGate components, supporting multiple locations and configuration methods.

SSL is ALWAYS enabled. When no certificates are found, self-signed certificates are
automatically generated.

Priority Order:
1. Explicit paths (CLI arguments)
2. Environment variables (SSL_CERTFILE/SSL_KEYFILE)
3. Standard locations (/WireGate/SSL_CERT, ./SSL_CERT, ./configs/ssl, /etc/ssl/wiregate)
4. Auto-generate self-signed certificates (fallback)

Copyright(C) 2024 NOXCIS [https://github.com/NOXCIS]
Under MIT License
"""

import os
import logging
import ipaddress
from pathlib import Path
from datetime import datetime, timedelta
from typing import Optional, Tuple, List

from ..Utilities.SSLConfig import (
    SSL_LOCATIONS,
    SSL_CERT_FILENAME,
    SSL_KEY_FILENAME,
    ENV_SSL_CERTFILE,
    ENV_SSL_KEYFILE,
    DEFAULT_SSL_DIR,
)
from .Settings import settings

logger = logging.getLogger('wiregate')


def generate_self_signed_cert(output_dir: Path = DEFAULT_SSL_DIR,
                               cert_filename: str = SSL_CERT_FILENAME,
                               key_filename: str = SSL_KEY_FILENAME) -> Tuple[str, str]:
    """
    Generate a self-signed certificate and key for WireGate.
    
    Args:
        output_dir: Directory to store the generated certificates
        cert_filename: Name for the certificate file (default: cert.pem)
        key_filename: Name for the key file (default: key.pem)
    
    Returns:
        Tuple of (cert_path, key_path)
        
    Raises:
        ImportError: If cryptography library is not installed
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
    
    # Ensure output directory exists
    output_dir.mkdir(parents=True, exist_ok=True)
    
    cert_path = output_dir / cert_filename
    key_path = output_dir / key_filename
    
    # Check if certs already exist and are still valid (more than 30 days until expiry)
    if cert_path.exists() and key_path.exists():
        try:
            with open(cert_path, 'rb') as f:
                existing_cert = x509.load_pem_x509_certificate(f.read(), default_backend())
            # Check if cert expires in more than 30 days
            if existing_cert.not_valid_after_utc > datetime.utcnow() + timedelta(days=30):
                logger.info(f"[SSL] Using existing self-signed certificate: {cert_path}")
                return str(cert_path), str(key_path)
            else:
                logger.info("[SSL] Existing certificate expires soon, regenerating...")
        except Exception as e:
            logger.warning(f"[SSL] Existing certificate invalid, regenerating: {e}")
    
    logger.info("[SSL] Generating self-signed certificate...")
    
    # Generate private key (RSA 4096-bit for better security)
    key = rsa.generate_private_key(
        public_exponent=65537,
        key_size=4096,
        backend=default_backend()
    )
    
    # Generate certificate
    subject = issuer = x509.Name([
        x509.NameAttribute(NameOID.COUNTRY_NAME, "US"),
        x509.NameAttribute(NameOID.STATE_OR_PROVINCE_NAME, "State"),
        x509.NameAttribute(NameOID.LOCALITY_NAME, "City"),
        x509.NameAttribute(NameOID.ORGANIZATION_NAME, "WireGate"),
        x509.NameAttribute(NameOID.COMMON_NAME, "wiregate.local"),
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
                x509.DNSName("wiregate"),
                x509.DNSName("wiregate.local"),
                x509.DNSName("*.local"),
                x509.IPAddress(ipaddress.IPv4Address("127.0.0.1")),
                x509.IPAddress(ipaddress.IPv4Address("10.2.0.3")),
                x509.IPAddress(ipaddress.IPv4Address("0.0.0.0")),
            ]),
            critical=False,
        )
        .add_extension(
            x509.BasicConstraints(ca=True, path_length=0),
            critical=True,
        )
        .sign(key, hashes.SHA256(), default_backend())
    )
    
    # Write key to file
    with open(key_path, 'wb') as f:
        f.write(key.private_bytes(
            encoding=serialization.Encoding.PEM,
            format=serialization.PrivateFormat.TraditionalOpenSSL,
            encryption_algorithm=serialization.NoEncryption()
        ))
    os.chmod(key_path, 0o600)  # Secure the private key
    
    # Write certificate to file
    with open(cert_path, 'wb') as f:
        f.write(cert.public_bytes(serialization.Encoding.PEM))
    os.chmod(cert_path, 0o644)
    
    logger.info(f"[SSL] Generated self-signed certificate: {cert_path}")
    logger.warning("[SSL] Using auto-generated self-signed certificate. For production, provide your own certificates.")
    
    return str(cert_path), str(key_path)


class SSLCertManager:
    """
    Manages SSL certificate retrieval with standardized location priority.
    
    This class provides a consistent way to find SSL certificates across
    the WireGate codebase, checking multiple sources in priority order.
    """
    
    def __init__(self,
                 cert_filename: str = SSL_CERT_FILENAME,
                 key_filename: str = SSL_KEY_FILENAME,
                 search_locations: Optional[List[Path]] = None):
        """
        Initialize SSL certificate manager.
        
        Args:
            cert_filename: Name of certificate file (default: cert.pem)
            key_filename: Name of key file (default: key.pem)
            search_locations: Custom list of locations to search (default: uses SSL_LOCATIONS)
        """
        self.cert_filename = cert_filename
        self.key_filename = key_filename
        self.search_locations = search_locations if search_locations is not None else SSL_LOCATIONS.copy()
    
    def find_certificates(self,
                         cert_path: Optional[str] = None,
                         key_path: Optional[str] = None) -> Optional[Tuple[str, str]]:
        """
        Find SSL certificate and key files.
        
        Priority order:
        1. Explicit paths provided as arguments
        2. Environment variables (SSL_CERTFILE, SSL_KEYFILE)
        3. Standard locations (SSL_LOCATIONS from SSLConfig)
        
        Args:
            cert_path: Explicit path to certificate file (optional)
            key_path: Explicit path to key file (optional)
            
        Returns:
            Tuple of (cert_path, key_path) if found, None otherwise
        """
        # Priority 1: Explicit paths provided as arguments
        if cert_path and key_path:
            if self._validate_cert_files(cert_path, key_path):
                logger.debug(f"[SSL] Using explicit certificate paths: {cert_path}, {key_path}")
                return (cert_path, key_path)
            else:
                logger.warning(f"[SSL] Explicit certificate paths invalid: {cert_path}, {key_path}")
        
        # Priority 2: Environment variables (via centralised settings)
        env_cert = settings.ssl_certfile or None
        env_key = settings.ssl_keyfile or None
        
        if env_cert and env_key:
            if self._validate_cert_files(env_cert, env_key):
                logger.debug(f"[SSL] Using certificates from environment variables: {env_cert}, {env_key}")
                return (env_cert, env_key)
            else:
                logger.warning(f"[SSL] Environment variable certificate paths invalid: {env_cert}, {env_key}")
        
        # Priority 3: Search standard locations
        for location in self.search_locations:
            cert_file = location / self.cert_filename
            key_file = location / self.key_filename
            
            if self._validate_cert_files(str(cert_file), str(key_file)):
                logger.debug(f"[SSL] Found certificates in standard location: {location}")
                return (str(cert_file), str(key_file))
        
        logger.debug("[SSL] No SSL certificates found in any location")
        return None
    
    def _validate_cert_files(self, cert_path: str, key_path: str) -> bool:
        """
        Validate that certificate and key files exist and are readable.
        
        Args:
            cert_path: Path to certificate file
            key_path: Path to key file
            
        Returns:
            True if both files exist and are readable, False otherwise
        """
        try:
            cert_file = Path(cert_path)
            key_file = Path(key_path)
            
            # Check existence
            if not cert_file.exists():
                logger.debug(f"[SSL] Certificate file not found: {cert_path}")
                return False
            
            if not key_file.exists():
                logger.debug(f"[SSL] Key file not found: {key_path}")
                return False
            
            # Check if they are files (not directories)
            if not cert_file.is_file():
                logger.warning(f"[SSL] Certificate path is not a file: {cert_path}")
                return False
            
            if not key_file.is_file():
                logger.warning(f"[SSL] Key path is not a file: {key_path}")
                return False
            
            # Check readability
            if not os.access(cert_file, os.R_OK):
                logger.warning(f"[SSL] Certificate file not readable: {cert_path}")
                return False
            
            if not os.access(key_file, os.R_OK):
                logger.warning(f"[SSL] Key file not readable: {key_path}")
                return False
            
            return True
            
        except Exception as e:
            logger.error(f"[SSL] Error validating certificate files: {e}")
            return False
    
    def get_certificates(self,
                        cert_path: Optional[str] = None,
                        key_path: Optional[str] = None,
                        auto_generate: bool = True) -> Tuple[str, str]:
        """
        Get SSL certificates, auto-generating if none found.
        
        SSL is always enabled. When no certificates are found in any location,
        self-signed certificates are automatically generated.
        
        Args:
            cert_path: Explicit path to certificate file (optional)
            key_path: Explicit path to key file (optional)
            auto_generate: If True (default), auto-generate self-signed certs when none found
            
        Returns:
            Tuple of (cert_path, key_path) - always returns valid paths
            
        Raises:
            ValueError: If auto_generate=False and certificates not found
            ImportError: If cryptography library not available for auto-generation
        """
        result = self.find_certificates(cert_path, key_path)
        
        if result is not None:
            return result
        
        if not auto_generate:
            locations_str = ', '.join(str(loc) for loc in self.search_locations)
            raise ValueError(
                f"[SSL] SSL certificates not found. "
                f"Searched locations: {locations_str}. "
                f"Set {ENV_SSL_CERTFILE}/{ENV_SSL_KEYFILE} environment variables, "
                f"or provide --certfile/--keyfile arguments."
            )
        
        # Auto-generate self-signed certificates
        logger.info("[SSL] No certificates found, generating self-signed certificates...")
        return generate_self_signed_cert()
    
    def get_search_locations_str(self) -> str:
        """
        Get a formatted string of all search locations.
        
        Returns:
            Comma-separated string of search locations
        """
        return ', '.join(str(loc) for loc in self.search_locations)


# =============================================================================
# Global Instance and Convenience Functions
# =============================================================================

# Global default instance
_default_manager = SSLCertManager()


def get_ssl_certificates(cert_path: Optional[str] = None,
                        key_path: Optional[str] = None,
                        auto_generate: bool = True) -> Tuple[str, str]:
    """
    Convenience function to get SSL certificates using the default manager.
    
    SSL is ALWAYS enabled. This function searches for certificates and
    auto-generates self-signed ones if none are found.
    
    Priority order:
    1. Explicit paths (if provided)
    2. Environment variables (SSL_CERTFILE/SSL_KEYFILE)
    3. Standard locations (/WireGate/SSL_CERT, ./SSL_CERT, ./configs/ssl, /etc/ssl/wiregate)
    4. Auto-generate self-signed certificates (fallback)
    
    Args:
        cert_path: Explicit path to certificate file (optional)
        key_path: Explicit path to key file (optional)
        auto_generate: If True (default), auto-generate self-signed certs when none found
        
    Returns:
        Tuple of (cert_path, key_path) - always returns valid paths
        
    Raises:
        ValueError: If auto_generate=False and certificates not found
        ImportError: If cryptography library not available for auto-generation
        
    Example:
        >>> # Simple usage - finds or auto-generates certificates
        >>> cert_path, key_path = get_ssl_certificates()
        >>> print(f"Using: {cert_path}")
        
        >>> # With explicit paths (highest priority)
        >>> cert_path, key_path = get_ssl_certificates(
        ...     cert_path='/custom/cert.pem',
        ...     key_path='/custom/key.pem'
        ... )
    """
    return _default_manager.get_certificates(cert_path, key_path, auto_generate)


def find_ssl_certificates(cert_path: Optional[str] = None,
                         key_path: Optional[str] = None) -> Optional[Tuple[str, str]]:
    """
    Alias for get_ssl_certificates() without the required parameter.
    
    This function is provided for semantic clarity when you just want to
    search for certificates without enforcing their presence.
    
    Args:
        cert_path: Explicit path to certificate file (optional)
        key_path: Explicit path to key file (optional)
        
    Returns:
        Tuple of (cert_path, key_path) if found, None otherwise
    """
    return _default_manager.find_certificates(cert_path, key_path)


def validate_ssl_certificates(cert_path: str, key_path: str) -> bool:
    """
    Validate that the given certificate and key files exist and are readable.
    
    Args:
        cert_path: Path to certificate file
        key_path: Path to key file
        
    Returns:
        True if both files are valid, False otherwise
    """
    return _default_manager._validate_cert_files(cert_path, key_path)

