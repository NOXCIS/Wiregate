# Security Implementation Guide

This document describes the security controls implemented in WireGate.

## Architecture Overview

```
┌─────────────────┐    ┌─────────────────┐    ┌─────────────────┐
│   Web Layer     │    │  Security Layer │    │  Command Layer  │
│                 │    │                 │    │                 │
│  Rate Limiting  │───▶│  SecurityManager│───▶│  SecureCommand  │
│  Brute Force    │    │  Input Validate │    │  Executor       │
│  Protection     │    │                 │    │                 │
└─────────────────┘    └─────────────────┘    │  Restricted     │
         │                       │            │  Shell          │
         ▼                       ▼            └─────────────────┘
┌─────────────────┐    ┌─────────────────┐              │
│   Redis         │    │  PostgreSQL     │              ▼
│   (Rate Limits) │    │  (Brute Force)  │    ┌─────────────────┐
└─────────────────┘    └─────────────────┘    │  System Commands│
                                              └─────────────────┘
```

## Middleware Stack

Security middleware is applied in this order (last added = first executed):

1. **BotProtectionMiddleware** - Blocks AI bots and scrapers
2. **CSRFProtectionMiddleware** - Validates CSRF tokens for state-changing methods
3. **SecurityHeadersMiddleware** - Security headers, method blocking, backup file protection
4. **RequestLoggingMiddleware** - API request logging for auditing
5. **RateLimitMiddleware** - Rate limiting with strict auth endpoint limits
6. **SessionMiddleware** - Session management with secure cookies
7. **CORSMiddleware** - CORS configuration

---

## 1. Rate Limiting

**Location:** `Src/wiregate/modules/Security/Security.py`, `fastapi_middleware.py`

### Features
- Multi-strategy limiting: standard, burst, and sliding window
- Redis cluster support with graceful degradation
- Per-endpoint configuration
- Real-time metrics

### Configuration
```bash
RATE_LIMIT_REQUESTS=100
RATE_LIMIT_WINDOW=3600
BURST_LIMIT_FACTOR=0.25
REDIS_HOST=redis
REDIS_PORT=6379
```

### Endpoint Limits
| Endpoint | Limit | Window |
| -------- | ----- | ------ |
| `/api/authenticate` | 10 requests | 5 minutes |
| Standard API | 100 requests | 60 seconds |

---

## 2. Brute Force Protection

**Location:** `Src/wiregate/modules/Security/Security.py`

### Features
- PostgreSQL-backed attempt tracking
- Automatic lockout after max attempts
- Time-based recovery
- Survives application restarts

### Configuration
```bash
BRUTE_FORCE_MAX_ATTEMPTS=5
BRUTE_FORCE_LOCKOUT_TIME=1800
BRUTE_FORCE_CLEANUP_INTERVAL=3600
```

---

## 3. CSRF Protection

**Location:** `Src/wiregate/modules/Security/fastapi_middleware.py`

### Implementation
- Token stored in session, sent via `X-CSRF-Token` header
- Enforced on POST, PUT, DELETE, PATCH methods
- Constant-time comparison prevents timing attacks
- 32-byte cryptographically secure tokens

### Exempt Endpoints
- `/api/authenticate` (no session exists)
- `/api/validate-csrf`
- `/api/handshake`
- `/api/health`

### Frontend Integration
- Token fetched after authentication
- Automatically included in request headers
- Cleared on logout

---

## 4. Secure Command Execution

**Location:** `Src/wiregate/modules/Security/SecureCommand.py`

### Features
- Whitelist-based execution
- Argument pattern validation
- Shell metacharacter blocking (`;`, `&&`, `|`, etc.)
- Timeout protection

### Allowed Commands
| Category | Commands |
| -------- | -------- |
| WireGuard | `wg`, `wg-quick`, `awg`, `awg-quick`, `amneziawg-go` |
| Network | `iptables`, `ip6tables`, `tc`, `ip` |
| System | `modprobe`, `lsmod`, `ps`, `pgrep`, `pkill`, `kill` |
| File Ops | `chmod`, `chown`, `mkdir`, `ln`, `rm`, `find`, `mknod` |
| Text | `tail`, `grep`, `sed`, `awk`, `head` |
| Custom | `tor`, `torflux`, `vanguards`, `traffic-weir` |

### Usage
```python
from wiregate.modules.Security import secure_executor

result = secure_executor.execute_wg_command(action="show", interface="wg0")
```

---

## 5. Input Validation

**Location:** `Src/wiregate/modules/Security/Security.py`

### SQL Injection Protection
- Parameterized queries via ORM
- Dangerous pattern detection (DROP, UNION, --, etc.)
- Stacked query prevention

### Path Traversal Protection
- Pattern detection (`../`, `..\`, URL encoding)
- Path normalization with `os.path.normpath()`
- Absolute path containment checks

### CRLF Injection Prevention
- CRLF sequence removal from input
- Header value sanitization
- Null byte and control character filtering

### Command Injection Prevention
- Whitelist-based command execution
- Shell metacharacter blocking
- Restricted shell wrapper

---

## 6. Security Headers

**Location:** `Src/wiregate/modules/Security/fastapi_middleware.py`

### Headers Applied
| Header | Value |
| ------ | ----- |
| X-Content-Type-Options | `nosniff` |
| X-Frame-Options | `DENY` |
| Referrer-Policy | `strict-origin-when-cross-origin` |
| Strict-Transport-Security | `max-age=31536000; includeSubDomains; preload` |
| Content-Security-Policy | Strict CSP with nonce-based scripts |
| Cache-Control | `no-cache, no-store, must-revalidate` |

### CSP Policy
```
default-src 'none';
script-src 'self' 'nonce-{nonce}' 'strict-dynamic';
style-src 'self';
img-src 'self' data: https://tile.openstreetmap.org;
font-src 'self';
connect-src 'self' https://raw.githubusercontent.com https://tile.openstreetmap.org;
frame-src 'none';
frame-ancestors 'none';
object-src 'none';
```

---

## 7. Session Security

**Location:** `Src/wiregate/modules/Security/fastapi_middleware.py`

### Cookie Settings
- `HttpOnly=True` - Prevents JavaScript access
- `Secure=True` - When HTTPS detected
- `SameSite=Lax` - CSRF protection

### Session Management
- Configurable timeout
- Activity-based expiration
- Session regeneration on authentication

```bash
SESSION_TIMEOUT=3600
SECURE_SESSION=true
```

---

## 8. File Upload Security

**Location:** `Src/wiregate/routes/snapshot_api.py`

### Protections
- Extension validation (`.7z` only)
- Content validation via ArchiveUtils
- Path traversal protection
- Size limits

### Blocked Patterns
```
.bak, .backup, .old, .orig, .tmp, .swp, ~, .git
backup/, wgdashboard_backup/
```

---

## 9. Bot Protection

**Location:** `Src/wiregate/modules/Security/fastapi_middleware.py`

### Blocked User-Agents
- OpenAI: GPTBot, ChatGPT-User
- Google: Google-Extended
- Anthropic: ClaudeBot, Claude-User
- Perplexity, Microsoft Copilot, DeepSeek, Meta AI, ByteDance
- Scrapers: CCBot, Baiduspider, YandexBot

---

## 10. Password Policy

**Location:** `Src/wiregate/modules/Security/Security.py`

### Requirements
- Minimum 8 characters
- At least one letter
- At least one number
- Not in common password list

---

## Environment Configuration

```bash
# Security
SECURITY_ENABLED=true
RATE_LIMIT_ENABLED=true
BRUTE_FORCE_ENABLED=true
SESSION_SECURITY=true

# Rate Limiting
RATE_LIMIT_REQUESTS=100
RATE_LIMIT_WINDOW=3600
BURST_LIMIT_FACTOR=0.25

# Brute Force
BRUTE_FORCE_MAX_ATTEMPTS=5
BRUTE_FORCE_LOCKOUT_TIME=1800

# Session
SESSION_TIMEOUT=3600
MAX_CONCURRENT_SESSIONS=5

# Redis
REDIS_HOST=redis
REDIS_PORT=6379
REDIS_PASSWORD=your_secure_password
```

---

## OWASP Top 10 Compliance

| Category | Status |
| -------- | ------ |
| A01 - Broken Access Control | ✅ CSRF, session management |
| A02 - Cryptographic Failures | ✅ HTTPS, bcrypt, secure cookies |
| A03 - Injection | ✅ SQL, command, path, CRLF prevention |
| A04 - Insecure Design | ✅ Defense in depth |
| A05 - Security Misconfiguration | ✅ Headers, method blocking |
| A06 - Vulnerable Components | ⚠️ Pin dependency versions |
| A07 - Auth Failures | ✅ Password policy, rate limiting |
| A08 - Data Integrity | ✅ SRI hashes, CSP |
| A09 - Logging Failures | ✅ Request logging |
| A10 - SSRF | ✅ Command whitelisting |

---

## Testing

### Rate Limiting
```bash
for i in {1..200}; do
  curl -X POST http://localhost:8080/api/login \
    -H "Content-Type: application/json" \
    -d '{"username":"test","password":"test"}'
done
```

### Brute Force
```bash
for i in {1..10}; do
  curl -X POST http://localhost:8080/api/login \
    -H "Content-Type: application/json" \
    -d '{"username":"admin","password":"wrong"}'
done
```

### Command Execution
```python
from wiregate.modules.Security import secure_executor

# Should work
secure_executor.execute_command('wg', ['show'])

# Should fail
secure_executor.execute_command('rm', ['-rf', '/'])
```
