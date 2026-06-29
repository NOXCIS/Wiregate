# Security Policy

## Supported Versions

| Version | Supported | Security Features |
| ------- | --------- | ----------------- |
| orangutan-v2.0.0+ | ✅ | Full Security Suite (production V2) |
| blowfish-beta-v3.0.0+ | ⚠️ | Legacy beta — upgrade to Orangutan |
| sol-beta-v2.3.3+ | ⚠️ | Legacy beta — upgrade to Orangutan |
| vidar (stable) | ❌ | Superseded by Orangutan V2 |
| < vidar | ❌ | No longer supported |

## Security Features

WireGate implements comprehensive security controls:

- **Distributed Rate Limiting** - Redis-backed with burst protection
- **Brute Force Protection** - PostgreSQL-based attempt tracking with automatic lockout
- **CSRF Protection** - Token-based validation on all state-changing operations
- **Secure Command Execution** - Whitelist-based with argument validation
- **Input Validation** - SQL injection, path traversal, CRLF, and command injection prevention
- **Security Headers** - CSP, HSTS, X-Frame-Options, and more
- **File Upload Security** - Extension filtering, size limits, content validation
- **Session Management** - Secure cookies, timeouts, activity tracking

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
