"""
Security module package for WireGate.

Rate limiting, secure command execution, hook-script validation, input validation,
startup checks, HTTP middleware, and FastAPI route dependencies.
"""
# This package re-exports its public API; the conditional ``__all__.extend`` below
# is not recognised by linters, so silence unused-import warnings for the aggregator.
# ruff: noqa: F401

from .Security import (
    SecurityManager,
    security_manager
)

from .SecureCommand import (
    SecureCommandExecutor,
    secure_executor,
    execute_secure_command,
    async_execute_secure_command,
    execute_wg_command,
    execute_awg_command,
    execute_file_operation,
    execute_wg_quick_command,
    execute_awg_quick_command,
    execute_ip_command,
    execute_awk_command,
    execute_grep_command,
    fix_runtime_permissions,
    async_execute_wg_command,
    async_execute_awg_command,
    async_execute_wg_quick_command,
    async_execute_awg_quick_command,
    async_execute_ip_command,
    async_fix_runtime_permissions,
)

from .DistributedRateLimitConfig import (
    DistributedRateLimitConfig,
    distributed_rate_limit_config
)

from .RateLimitMetrics import (
    RateLimitMetrics,
    rate_limit_metrics
)

# FastAPI components
try:
    from .SecurityMiddleware import (
        BotProtectionMiddleware,
        CSRFProtectionMiddleware,
        SecurityHeadersMiddleware,
        RequestLoggingMiddleware,
        RateLimitMiddleware,
        SessionMiddleware,
        configure_cors
    )
    from .RouteDependencies import (
        get_security_manager,
        verify_api_key_dependency,
        get_current_user,
        require_authentication as fastapi_require_auth,
        get_optional_user,
        check_brute_force,
        validate_csrf_token
    )
    FASTAPI_AVAILABLE = True
except ImportError as e:
    import logging
    logging.getLogger(__name__).warning(f"FastAPI components not available: {e}")
    FASTAPI_AVAILABLE = False

__all__ = [
    # Security module exports
    'SecurityManager',
    'security_manager',
    
    # SecureCommand module exports
    'SecureCommandExecutor',
    'secure_executor',
    'execute_secure_command',
    'async_execute_secure_command',
    'execute_wg_command',
    'execute_awg_command',
    'execute_file_operation',
    'execute_wg_quick_command',
    'execute_awg_quick_command',
    'execute_ip_command',
    'execute_awk_command',
    'execute_grep_command',
    'fix_runtime_permissions',
    'async_execute_wg_command',
    'async_execute_awg_command',
    'async_execute_wg_quick_command',
    'async_execute_awg_quick_command',
    'async_execute_ip_command',
    'async_fix_runtime_permissions',
    
    # Rate limiting exports
    'DistributedRateLimitConfig',
    'distributed_rate_limit_config',
    'RateLimitMetrics',
    'rate_limit_metrics',
]

# Add FastAPI exports if available
if FASTAPI_AVAILABLE:
    __all__.extend([
        # HTTP security middleware
        'BotProtectionMiddleware',
        'CSRFProtectionMiddleware',
        'SecurityHeadersMiddleware',
        'RequestLoggingMiddleware',
        'RateLimitMiddleware',
        'SessionMiddleware',
        'configure_cors',
        
        # Route dependency injection
        'get_security_manager',
        'verify_api_key_dependency',
        'get_current_user',
        'fastapi_require_auth',
        'get_optional_user',
        'check_brute_force',
        'validate_csrf_token',
    ])
