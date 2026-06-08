"""
Security module for Wiregate
Implements rate limiting, brute force protection, input validation, and security utilities
"""
import time
import secrets
import re
import os
import logging
import bcrypt
from typing import Dict, List, Tuple

# Set up logger
logger = logging.getLogger(__name__)
try:
    import redis
except ImportError:
    redis = None
from ..Config import (
    redis_host, redis_port, redis_db, redis_password,
    RATE_LIMIT_REQUESTS, RATE_LIMIT_WINDOW, BRUTE_FORCE_MAX_ATTEMPTS,
    BRUTE_FORCE_LOCKOUT_TIME
)
from .RateLimitMetrics import rate_limit_metrics

# Centralised validation helpers (formerly inline in SecurityManager)
from ..validation import (  # noqa: F401 — re-used by instance methods below
    PATH_TRAVERSAL_PATTERNS,
    DANGEROUS_EXTENSIONS,
    validate_path,
    validate_filename,
    validate_ip_address,
    validate_port,
    validate_password_policy,
    validate_redirect_url,
    sanitize_input,
    sanitize_for_header,
)

class SecurityManager:
    """Centralized security management for Wiregate"""
    
    def __init__(self):
        if redis is not None:
            try:
                # Try Redis cluster first, fallback to single instance
                if hasattr(redis, 'RedisCluster'):
                    try:
                        self.redis_client = redis.RedisCluster(
                            startup_nodes=[{"host": redis_host, "port": redis_port}],
                            password=redis_password,
                            decode_responses=True,
                            socket_connect_timeout=5,
                            socket_timeout=5,
                            skip_full_coverage_check=True
                        )
                        # Test cluster connection
                        self.redis_client.ping()
                        self.is_cluster = True
                    except Exception:
                        # Fallback to single Redis instance
                        self.redis_client = redis.Redis(
                            host=redis_host,
                            port=redis_port,
                            db=redis_db,
                            password=redis_password,
                            decode_responses=True,
                            socket_connect_timeout=5,
                            socket_timeout=5
                        )
                        self.is_cluster = False
                else:
                    self.redis_client = redis.Redis(
                        host=redis_host,
                        port=redis_port,
                        db=redis_db,
                        password=redis_password,
                        decode_responses=True,
                        socket_connect_timeout=5,
                        socket_timeout=5
                    )
                    self.is_cluster = False
            except Exception:
                self.redis_client = None
                self.is_cluster = False
        else:
            self.redis_client = None
            self.is_cluster = False
        
        # Initialize metrics
        rate_limit_metrics.redis_client = self.redis_client
        
        # Initialize database manager for brute force protection (lazy — lifespan / first use)
        self.db_manager = None
        self._db_initialized = False
        
        # Security patterns — aliased from the central validation module so that
        # existing code referencing ``security_manager.path_traversal_patterns``
        # or ``security_manager.dangerous_extensions`` continues to work.
        self.path_traversal_patterns = PATH_TRAVERSAL_PATTERNS
        self.dangerous_extensions = DANGEROUS_EXTENSIONS
    
    async def init_db_async(self) -> None:
        """Initialize database manager asynchronously for brute force protection.
        
        This should be called during FastAPI startup to properly initialize
        the async database connection and create required tables.
        """
        if self._db_initialized:
            return
        
        try:
            from wiregate.modules.DataBase import get_redis_manager
            self.db_manager = await get_redis_manager()
            
            # Create brute force table if it doesn't exist.
            #
            # This MUST match the canonical schema owned by the Alembic baseline
            # (Src/wiregate/migrations/versions/0001_baseline_fixed_tables.py) and
            # the read/write helpers in the DB managers, which key on `identifier`
            # (PRIMARY KEY) and the columns attempts/locked_until/last_attempt/
            # updated_at. A previous divergent schema here (id AUTOINCREMENT,
            # first_attempt, identifier without a PK) raced with those creators
            # via CREATE TABLE IF NOT EXISTS and could win, leaving the table
            # without a usable primary key for the upsert paths.
            brute_force_schema = {
                'identifier': 'VARCHAR PRIMARY KEY',
                'attempts': 'INTEGER DEFAULT 0',
                'locked_until': 'TIMESTAMP',
                'last_attempt': 'TIMESTAMP',
                'updated_at': 'TIMESTAMP DEFAULT CURRENT_TIMESTAMP'
            }
            await self.db_manager.create_table('brute_force_attempts', brute_force_schema)
            self._db_initialized = True
            logger.info("Brute force protection database initialized")
        except Exception as e:
            logger.error(f"Failed to initialize database for brute force protection: {e}")
            self.db_manager = None
    
    async def _ensure_db_initialized(self) -> bool:
        """Ensure database is initialized before use."""
        if not self._db_initialized and self.db_manager is None:
            await self.init_db_async()
        return self.db_manager is not None
    
    def constant_time_compare(self, val1: str, val2: str) -> bool:
        """Compare two strings in constant time to prevent timing attacks"""
        import hmac
        return hmac.compare_digest(val1.encode(), val2.encode())
    
    def verify_api_key(self, provided_key: str, key_hashes: List[str]) -> bool:
        """Verify API key against bcrypt hashes.
        
        Args:
            provided_key: The plain-text API key provided by the client
            key_hashes: List of bcrypt hashes to check against
            
        Returns:
            True if the key matches any hash, False otherwise
            
        Note: bcrypt.checkpw is already constant-time safe against timing attacks.
        """
        if not provided_key or not key_hashes:
            return False
        
        key_bytes = provided_key.encode('utf-8')
        
        # Check against each stored hash
        for key_hash in key_hashes:
            try:
                # Skip legacy/invalid hashes
                if not key_hash or key_hash == 'LEGACY_EXPIRED':
                    continue
                    
                if bcrypt.checkpw(key_bytes, key_hash.encode('utf-8')):
                    return True
            except (ValueError, TypeError) as e:
                # Invalid hash format - log and continue
                logger.warning(f"Invalid API key hash format encountered: {e}")
                continue
        return False
    
    def is_rate_limited(self, identifier: str, limit: int = None, window: int = None) -> Tuple[bool, Dict]:
        """Check if request is rate limited with distributed support"""
        if self.redis_client is None:
            return False, {}
            
        limit = limit or RATE_LIMIT_REQUESTS
        window = window or RATE_LIMIT_WINDOW
        
        current_time = int(time.time())
        window_start = current_time - window
        key = f"rate_limit:{identifier}"
        
        try:
            # Use Redis pipeline for atomic operations
            pipe = self.redis_client.pipeline()
            
            # Remove old entries
            pipe.zremrangebyscore(key, 0, window_start)
            
            # Count current requests
            pipe.zcard(key)
            
            # Add current request with microsecond precision for better distribution
            pipe.zadd(key, {f"{current_time}.{int(time.time() * 1000000) % 1000000}": current_time})
            
            # Set expiration
            pipe.expire(key, window)
            
            results = pipe.execute()
            current_requests = results[1]
            
            is_limited = current_requests >= limit
            
            return is_limited, {
                'current_requests': current_requests,
                'limit': limit,
                'window': window,
                'reset_time': current_time + window,
                'remaining_requests': max(0, limit - current_requests)
            }
            
        except Exception as e:
            # If Redis fails, allow the request but log the error
            logger.error(f"Rate limiting error: {e}")
            return False, {}
    
    def is_distributed_rate_limited(self, identifier: str, limit: int = None, window: int = None, 
                                   burst_limit: int = None) -> Tuple[bool, Dict]:
        """Advanced distributed rate limiting with burst protection"""
        if self.redis_client is None:
            return False, {}
            
        limit = limit or RATE_LIMIT_REQUESTS
        window = window or RATE_LIMIT_WINDOW
        burst_limit = burst_limit or (limit // 4)  # 25% of normal limit for burst
        
        current_time = int(time.time())
        window_start = current_time - window
        burst_window = 60  # 1 minute burst window
        
        # Keys for different rate limiting strategies
        rate_key = f"rate_limit:{identifier}"
        burst_key = f"burst_limit:{identifier}"
        sliding_key = f"sliding_limit:{identifier}"
        
        try:
            pipe = self.redis_client.pipeline()
            
            # 1. Standard rate limiting
            pipe.zremrangebyscore(rate_key, 0, window_start)
            pipe.zcard(rate_key)
            pipe.zadd(rate_key, {f"{current_time}.{int(time.time() * 1000000) % 1000000}": current_time})
            pipe.expire(rate_key, window)
            
            # 2. Burst protection (short window)
            burst_start = current_time - burst_window
            pipe.zremrangebyscore(burst_key, 0, burst_start)
            pipe.zcard(burst_key)
            pipe.zadd(burst_key, {f"{current_time}.{int(time.time() * 1000000) % 1000000}": current_time})
            pipe.expire(burst_key, burst_window)
            
            # 3. Sliding window (more precise)
            pipe.zremrangebyscore(sliding_key, 0, window_start)
            pipe.zcard(sliding_key)
            pipe.zadd(sliding_key, {f"{current_time}.{int(time.time() * 1000000) % 1000000}": current_time})
            pipe.expire(sliding_key, window)
            
            results = pipe.execute()
            
            # Extract results
            current_requests = results[1]
            burst_requests = results[6]
            sliding_requests = results[11]
            
            # Check all limits
            is_rate_limited = current_requests >= limit
            is_burst_limited = burst_requests >= burst_limit
            is_sliding_limited = sliding_requests >= limit
            
            # Overall limiting decision
            is_limited = is_rate_limited or is_burst_limited or is_sliding_limited
            
            # Record metrics
            limit_type = None
            if is_burst_limited:
                limit_type = 'burst'
            elif is_sliding_limited:
                limit_type = 'sliding'
            elif is_rate_limited:
                limit_type = 'rate'
            
            try:
                rate_limit_metrics.record_request(
                    identifier=identifier,
                    endpoint='unknown',
                    is_limited=is_limited,
                    limit_type=limit_type
                )
            except Exception:
                pass
            
            return is_limited, {
                'current_requests': current_requests,
                'burst_requests': burst_requests,
                'sliding_requests': sliding_requests,
                'limit': limit,
                'burst_limit': burst_limit,
                'window': window,
                'reset_time': current_time + window,
                'remaining_requests': max(0, limit - current_requests),
                'is_rate_limited': is_rate_limited,
                'is_burst_limited': is_burst_limited,
                'is_sliding_limited': is_sliding_limited
            }
            
        except Exception as e:
            logger.error(f"Distributed rate limiting error: {e}")
            return False, {}
    
    def get_rate_limit_status(self, identifier: str) -> Dict:
        """Get current rate limit status for an identifier"""
        if self.redis_client is None:
            return {'status': 'disabled'}
            
        current_time = int(time.time())
        window = RATE_LIMIT_WINDOW
        window_start = current_time - window
        
        try:
            rate_key = f"rate_limit:{identifier}"
            burst_key = f"burst_limit:{identifier}"
            
            pipe = self.redis_client.pipeline()
            pipe.zremrangebyscore(rate_key, 0, window_start)
            pipe.zcard(rate_key)
            pipe.zcard(burst_key)
            pipe.ttl(rate_key)
            
            results = pipe.execute()
            
            return {
                'status': 'active',
                'current_requests': results[1],
                'burst_requests': results[2],
                'ttl': results[3],
                'window_remaining': max(0, window - (current_time - window_start))
            }
            
        except Exception as e:
            logger.error(f"Rate limit status error: {e}")
            return {'status': 'error', 'error': str(e)}
    
    def reset_rate_limit(self, identifier: str) -> bool:
        """Reset rate limit for an identifier (admin function)"""
        if self.redis_client is None:
            return False
            
        try:
            keys = [
                f"rate_limit:{identifier}",
                f"burst_limit:{identifier}",
                f"sliding_limit:{identifier}"
            ]
            self.redis_client.delete(*keys)
            return True
        except Exception as e:
            logger.error(f"Rate limit reset error: {e}")
            return False
    
    async def check_brute_force(self, identifier: str) -> Tuple[bool, Dict]:
        """Check if identifier is locked due to brute force attempts"""
        if not await self._ensure_db_initialized():
            return False, {'attempts': 0, 'locked_until': None}
        
        try:
            data = await self.db_manager.get_brute_force_attempts(identifier)
            attempts = data.get('attempts', 0)
            locked_until = data.get('locked_until')
            
            if attempts >= BRUTE_FORCE_MAX_ATTEMPTS and locked_until:
                # Check if lockout period has expired
                from datetime import datetime
                now = datetime.now(locked_until.tzinfo) if locked_until.tzinfo else datetime.now()
                
                if now < locked_until:
                    remaining_time = int((locked_until - now).total_seconds())
                    return True, {
                        'attempts': attempts,
                        'locked_until': int(locked_until.timestamp()),
                        'remaining_time': remaining_time
                    }
                else:
                    # Lockout expired, clear attempts
                    await self.db_manager.clear_brute_force_attempts(identifier)
                    return False, {'attempts': 0, 'locked_until': None}
            
            return False, {'attempts': attempts, 'locked_until': None}
            
        except Exception as e:
            logger.error(f"Brute force check error: {e}")
            return False, {'attempts': 0, 'locked_until': None}
    
    def record_session_expiration(self, identifier: str) -> None:
        """Record session expiration time for grace period in rate limiting"""
        if self.redis_client is None:
            return
        try:
            key = f"session_expiration:{identifier}"
            current_time = int(time.time())
            # Store expiration timestamp, expire after 2 minutes (grace period window)
            self.redis_client.setex(key, 120, current_time)
        except Exception as e:
            logger.error(f"Error recording session expiration: {e}")
    
    def has_recent_session_expiration(self, identifier: str, grace_period: int = 120) -> bool:
        """Check if there was a recent session expiration (within grace period)"""
        if self.redis_client is None:
            return False
        try:
            key = f"session_expiration:{identifier}"
            expiration_time = self.redis_client.get(key)
            if expiration_time:
                expiration_ts = int(expiration_time)
                current_time = int(time.time())
                return (current_time - expiration_ts) <= grace_period
        except Exception as e:
            logger.error(f"Error checking session expiration: {e}")
        return False
    
    async def record_failed_attempt(self, identifier: str) -> None:
        """Record a failed authentication attempt"""
        if not await self._ensure_db_initialized():
            return
        
        try:
            await self.db_manager.record_brute_force_attempt(
                identifier, 
                BRUTE_FORCE_MAX_ATTEMPTS, 
                BRUTE_FORCE_LOCKOUT_TIME
            )
        except Exception as e:
            logger.error(f"Failed to record brute force attempt: {e}")
    
    async def clear_failed_attempts(self, identifier: str) -> None:
        """Clear failed attempts for successful authentication"""
        if not await self._ensure_db_initialized():
            return
        
        try:
            await self.db_manager.clear_brute_force_attempts(identifier)
        except Exception as e:
            logger.error(f"Failed to clear brute force attempts: {e}")
    
    def validate_path(self, file_path: str, base_path: str = None) -> Tuple[bool, str]:
        """Validate file path to prevent path traversal attacks.

        Delegates to the standalone ``validate_path`` in ``..validation``.
        """
        return validate_path(file_path, base_path)

    def validate_filename(self, filename: str) -> Tuple[bool, str]:
        """Validate filename for security.

        Delegates to the standalone ``validate_filename`` in ``..validation``.
        """
        return validate_filename(filename)

    def sanitize_input(self, input_str: str, max_length: int = 1000) -> str:
        """Sanitize user input — delegates to ``..validation.sanitize_input``."""
        return sanitize_input(input_str, max_length)

    def sanitize_for_header(self, value: str) -> str:
        """Sanitize value for HTTP headers — delegates to ``..validation.sanitize_for_header``."""
        return sanitize_for_header(value)

    def validate_ip_address(self, ip: str) -> bool:
        """Validate IP address format.

        Delegates to the standalone ``validate_ip_address`` in ``..validation``.
        """
        return validate_ip_address(ip)

    def validate_port(self, port: str) -> bool:
        """Validate port number.

        Delegates to the standalone ``validate_port`` in ``..validation``.
        """
        return validate_port(port)
    
    def generate_secure_token(self, length: int = 32) -> str:
        """Generate a cryptographically secure token"""
        return secrets.token_urlsafe(length)
    
    def hash_password(self, password: str) -> str:
        """Hash password using secure method"""
        import bcrypt
        return bcrypt.hashpw(password.encode('utf-8'), bcrypt.gensalt()).decode('utf-8')
    
    def verify_password(self, password: str, hashed: str) -> bool:
        """Verify password against hash"""
        import bcrypt
        try:
            return bcrypt.checkpw(password.encode('utf-8'), hashed.encode('utf-8'))
        except Exception:
            return False
    
    def validate_password_policy(self, password: str) -> Tuple[bool, str]:
        """Validate password against security policy.

        Delegates to the standalone ``validate_password_policy`` in ``..validation``.
        """
        return validate_password_policy(password)

    def validate_redirect_url(self, redirect_url: str, allowed_domains: list = None) -> Tuple[bool, str]:
        """Validate redirect URL to prevent open redirect attacks.

        Delegates to the standalone ``validate_redirect_url`` in ``..validation``.
        """
        return validate_redirect_url(redirect_url, allowed_domains)

# Global security manager instance
security_manager = SecurityManager()
