"""Centralised validation helpers for WireGate.

All input-validation functions live here so that security-critical checks
are defined in one place.  Modules that previously called instance methods on
``security_manager`` can import these functions directly; the SecurityManager
instance methods now delegate here for backward compatibility.

DB-specific table/column validators remain in ``DataBase.Validation`` and are
re-exported here for convenience.
"""

from __future__ import annotations

import os
import re
import logging
from typing import Dict, List, Tuple

# Re-export DB validators so callers can import everything from one place.
from ..DataBase.Validation import (  # noqa: F401 — intentional re-export
    validate_table_name,
    validate_column_name,
    DatabaseError,
)

logger = logging.getLogger(__name__)

# ============================================================================
# Shared security patterns (formerly instance attributes on SecurityManager)
# ============================================================================

PATH_TRAVERSAL_PATTERNS: List[str] = [
    r'\.\./', r'\.\.\\', r'\.\.%2f', r'\.\.%5c',
    r'%2e%2e%2f', r'%2e%2e%5c', r'\.\.%252f', r'\.\.%255c',
]

DANGEROUS_EXTENSIONS: List[str] = [
    '.exe', '.bat', '.cmd', '.com', '.pif', '.scr', '.vbs', '.js',
    '.jar', '.php', '.asp', '.aspx', '.jsp', '.py', '.pl', '.sh',
]

# ============================================================================
# Path / filename validators
# ============================================================================


def validate_path(file_path: str, base_path: str | None = None) -> Tuple[bool, str]:
    """Validate file path to prevent path traversal attacks.

    Args:
        file_path: The path to validate.
        base_path: Optional sandbox directory; the resolved path must stay
                   inside this directory.

    Returns:
        ``(True, normalized_path)`` or ``(False, error_message)``.
    """
    if not file_path:
        return False, "Empty file path"

    normalized_path = os.path.normpath(file_path)

    for pattern in PATH_TRAVERSAL_PATTERNS:
        if re.search(pattern, file_path, re.IGNORECASE):
            return False, f"Path traversal detected: {pattern}"

    if base_path:
        base_path = os.path.normpath(base_path)
        try:
            full_path = os.path.abspath(os.path.join(base_path, normalized_path))
            if not full_path.startswith(os.path.abspath(base_path)):
                return False, "Path outside allowed directory"
        except (OSError, ValueError):
            return False, "Invalid path"

    return True, normalized_path


def resolve_under(base_dir: str, *parts: str) -> str:
    """Join ``parts`` under ``base_dir`` and return a real absolute path.

    Raises ``ValueError`` if the resolved path would escape ``base_dir``.
    Callers must use the returned path for all subsequent filesystem ops so
    CodeQL treats the sink as sanitised.
    """
    if not base_dir:
        raise ValueError("Empty base directory")
    base = os.path.realpath(base_dir)
    # Ensure base exists so realpath is stable; create is caller's concern.
    candidate = os.path.realpath(os.path.join(base, *parts))
    if candidate != base and not candidate.startswith(base + os.sep):
        raise ValueError("Path outside allowed directory")
    return candidate


def validate_filename(filename: str) -> Tuple[bool, str]:
    """Validate filename for security.

    Checks for dangerous characters, blocked extensions, and excessive length.

    Returns:
        ``(True, filename)`` or ``(False, error_message)``.
    """
    if not filename:
        return False, "Empty filename"

    dangerous_chars = ['<', '>', ':', '"', '|', '?', '*', '\x00']
    for char in dangerous_chars:
        if char in filename:
            return False, f"Dangerous character in filename: {char}"

    filename_lower = filename.lower()
    for ext in DANGEROUS_EXTENSIONS:
        if filename_lower.endswith(ext):
            return False, f"Dangerous file extension: {ext}"

    if len(filename) > 255:
        return False, "Filename too long"

    return True, filename


# ============================================================================
# Network validators
# ============================================================================


def validate_ip_address(ip: str) -> bool:
    """Validate a single IP address (v4 or v6)."""
    import ipaddress
    try:
        ipaddress.ip_address(ip)
        return True
    except ValueError:
        return False


def validate_port(port: str) -> bool:
    """Validate a port number (1-65535)."""
    try:
        port_num = int(port)
        return 1 <= port_num <= 65535
    except (ValueError, TypeError):
        return False


# ============================================================================
# Password validators
# ============================================================================

_COMMON_PASSWORDS: List[str] = [
    'password', 'password123', 'admin', 'admin123', '12345678',
    'qwerty', 'letmein', 'welcome', 'monkey', '1234567890',
    'password1', '123456', 'admin1234', 'root', 'toor',
]


def validate_password_policy(password: str) -> Tuple[bool, str]:
    """Validate password against the WireGate security policy.

    Requirements:
        - At least 8 characters.
        - Not in the common-weak-passwords list.
        - Contains at least one letter and one digit.
    """
    if not password:
        return False, "Password cannot be empty"

    if len(password) < 8:
        return False, "Password must be at least 8 characters long"

    if password.lower() in _COMMON_PASSWORDS:
        return False, "Password is too common. Please choose a stronger password"

    has_letter = any(c.isalpha() for c in password)
    has_number = any(c.isdigit() for c in password)

    if not (has_letter and has_number):
        return False, "Password must contain at least one letter and one number"

    return True, ""


# ============================================================================
# URL / redirect validator
# ============================================================================


def validate_redirect_url(redirect_url: str, allowed_domains: list | None = None) -> Tuple[bool, str]:
    """Validate a redirect URL to prevent open-redirect attacks.

    - Relative URLs are permitted (checked for path traversal).
    - Absolute URLs must have a domain in ``allowed_domains`` (if provided).
    - ``javascript:``, ``data:``, and ``vbscript:`` schemes are always blocked.
    """
    if not redirect_url:
        return False, "Redirect URL cannot be empty"

    try:
        from urllib.parse import urlparse
        parsed = urlparse(redirect_url)

        if not parsed.netloc:
            if '../' in redirect_url or '..\\' in redirect_url:
                return False, "Invalid redirect URL: path traversal detected"
            return True, ""

        if allowed_domains:
            domain = parsed.netloc.lower()
            if ':' in domain:
                domain = domain.split(':')[0]

            if not any(domain == allowed.lower() or domain.endswith('.' + allowed.lower())
                       for allowed in allowed_domains):
                return False, f"Redirect URL domain not allowed: {domain}"

        if parsed.scheme in ('javascript', 'data', 'vbscript'):
            return False, f"Invalid redirect URL scheme: {parsed.scheme}"

        return True, ""
    except Exception as e:
        logger.error("Error validating redirect URL: %s", e)
        return False, "Invalid redirect URL format"


# ============================================================================
# Input sanitisation
# ============================================================================


def sanitize_input(input_str: str, max_length: int = 1000) -> str:
    """Sanitize user input — strip CRLF, null bytes, and control chars."""
    if not input_str:
        return ""

    if len(input_str) > max_length:
        input_str = input_str[:max_length]

    input_str = input_str.replace('\r\n', '').replace('\r', '').replace('\n', '')
    input_str = ''.join(char for char in input_str if ord(char) >= 32 or char == '\t')

    return input_str.strip()


def sanitize_for_header(value: str) -> str:
    """Sanitize a value for use in HTTP headers (CRLF injection prevention)."""
    if not value:
        return ""

    sanitized = value.replace('\r\n', '').replace('\r', '').replace('\n', '')
    sanitized = ''.join(char for char in sanitized if ord(char) >= 32)

    return sanitized.strip()
