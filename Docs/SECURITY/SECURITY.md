# Security Policy

## Supported Versions

| Version | Supported | Security Features |
| ------- | --------- | ----------------- |
| 3.0.0+ (Rust + Dioxus) | ✅ | Current release |
| orangutan-v2.0.0 – 2.0.1 | ⚠️ | Security fixes only; upgrade to 3.0 |
| blowfish-beta-v3.0.0 | ⚠️ | Legacy beta — upgrade |
| sol-beta-v2.3.3 and older | ❌ | No longer supported |

## Security Features

WireGate implements comprehensive security controls:

- **Rate Limiting** - Per-client sliding windows for login and API routes, with 429 `retry_after`
- **Brute Force Protection** - Persisted attempt tracking in SQLite/PostgreSQL with automatic lockout
- **CSRF Protection** - Constant-time token validation on authenticated state-changing requests
- **Secure Command Execution** - No shell, allow-listed programs and validated arguments
- **Input Validation** - SQL injection, path traversal, CRLF, and command injection prevention
- **Security Headers** - `nosniff`, `X-Frame-Options: DENY`, referrer policy, CORP, permissions policy
- **File Upload Security** - Extension filtering, size limits, content validation
- **Session Management** - AES-256-GCM cookies, HttpOnly/SameSite/Secure, token binding, timeouts

For detailed implementation, see [IMPLEMENTATION.md](./IMPLEMENTATION.md).

## Reporting Security Vulnerabilities

If you discover a security vulnerability in WireGate, please report it responsibly:

1. **DO NOT** create a public GitHub issue
2. Email security details to: **support@wiregate.org**
3. Include:
   - Description of the vulnerability
   - Steps to reproduce
   - Potential impact
   - Suggested fix (if any)

## Response Process

| Stage | Timeline |
| ----- | -------- |
| Acknowledgment | Within 48 hours |
| Assessment | Within 7 days |
| Fix Development | Critical issues within 30 days |
| Disclosure | Coordinated after fix is available |

## Best Practices

### For Administrators
- Use the latest stable version
- Keep dependencies updated
- Monitor security advisories
- Use strong authentication
- Enable logging and monitoring
- Restrict network access to dashboard

### For Developers
- Follow secure coding practices
- Validate all inputs
- Use parameterized queries
- Implement proper error handling
- Conduct regular security audits
