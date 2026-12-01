"""
Centralized error handling for WireGate API route handlers.

Provides:
- Custom exception classes for common failure modes
- error_response() for building standardized error JSON responses
- @handle_errors decorator for wrapping route handlers
"""

import functools
import logging

from fastapi.responses import JSONResponse

logger = logging.getLogger('wiregate')

# ---------------------------------------------------------------------------
# Custom Exception Classes
# ---------------------------------------------------------------------------


class ConfigNotFoundError(Exception):
    """Raised when a WireGuard configuration is not found (404)."""


class PeerNotFoundError(Exception):
    """Raised when a peer is not found within a configuration (404)."""


class ValidationError(Exception):
    """Raised when input validation fails (400)."""


# Re-export existing exceptions for convenience
from ...modules.DataBase.Validation import DatabaseError  # noqa: E402
from ...modules.Tor.service import TorError  # noqa: E402

# ---------------------------------------------------------------------------
# Exception → (HTTP status, error_type string, log level)
# ---------------------------------------------------------------------------

_EXCEPTION_MAP = {
    ConfigNotFoundError: (404, "ConfigNotFoundError", "warning"),
    PeerNotFoundError: (404, "PeerNotFoundError", "warning"),
    ValidationError: (400, "ValidationError", "warning"),
    DatabaseError: (500, "DatabaseError", "error"),
    TorError: (500, "TorError", "error"),
}

# ---------------------------------------------------------------------------
# Error Response Builder
# ---------------------------------------------------------------------------


def error_response(message, status_code=500, data=None, error_type=None):
    """Build a standardized error JSON response.

    Args:
        message: Human-readable error message.
        status_code: HTTP status code (default 500).
        data: Optional additional error data.
        error_type: Optional error type string (e.g. "ValidationError").

    Returns:
        JSONResponse with the standard WireGate error envelope.
    """
    return JSONResponse(
        content={
            "status": False,
            "message": str(message),
            "data": data,
            "error": error_type,
        },
        status_code=status_code,
    )


# ---------------------------------------------------------------------------
# Route Error Decorator
# ---------------------------------------------------------------------------


def handle_errors(log_message=None):
    """Decorator that catches exceptions in route handlers and returns
    standardized error responses.

    Usage::

        @router.post('/myEndpoint')
        @handle_errors("Failed to process my endpoint")
        async def my_handler(...):
            ...

    Recognises :class:`ConfigNotFoundError`, :class:`PeerNotFoundError`,
    :class:`ValidationError`, :class:`DatabaseError`, and :class:`TorError`
    and maps them to appropriate HTTP status codes.  Any other exception
    is logged as a 500 Internal Server Error.

    Args:
        log_message: Optional prefix for log messages. Defaults to the
                     function name.
    """

    def decorator(func):
        label = log_message or func.__name__

        @functools.wraps(func)
        async def wrapper(*args, **kwargs):
            try:
                return await func(*args, **kwargs)
            except tuple(_EXCEPTION_MAP.keys()) as e:
                status_code, error_type, log_level = _EXCEPTION_MAP[type(e)]
                log_fn = getattr(logger, log_level)
                log_fn("%s: %s", label, type(e).__name__)
                # Prefer a plain string argument over str(exception) so stack
                # frames never flow into the JSON response body.
                detail = e.args[0] if e.args and isinstance(e.args[0], str) else error_type
                if not isinstance(detail, str) or "\n" in detail:
                    detail = error_type
                return error_response(
                    detail, status_code=status_code, error_type=error_type
                )
            except Exception:
                logger.error("%s: unhandled exception", label, exc_info=True)
                return error_response(
                    "An internal error occurred",
                    status_code=500,
                    error_type="InternalError",
                )

        return wrapper

    return decorator
