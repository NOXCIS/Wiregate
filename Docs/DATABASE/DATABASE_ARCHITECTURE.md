# WireGate Database System Architecture

This document describes the WireGate 3.0 persistence layer: SQLx repositories over SQLite or PostgreSQL, optional Redis caching, dynamic per-configuration tables, and the additive schema bootstrap that upgrades V2 databases in place.

## Overview

WireGate supports two deployment modes. **Simple mode** uses SQLite and requires no external service. **Scale mode** uses PostgreSQL for shared persistence and optionally Redis for shared cache state. Both modes use the same repository code (`wiregate-store`) and the same V2-compatible table layout.

## Architecture Components

### 1. Application Layer

```
┌──────────────────────┐   ┌──────────────────────┐   ┌──────────────────────┐
│ Dioxus UI (web/desktop)│  │ wiregate-api (axum) │   │ wiregate-store       │
│ • Database settings  │◄─►│ • /api/database/*   │◄─►│ • Store / PeerRepository│
│ • LDAP / email       │   │ • /api/ldap, /email │   │ • schema bootstrap   │
└──────────────────────┘   └──────────────────────┘   └──────────┬───────────┘
                                                                  │
                                             SQLx AnyPool ────────┼──────────► SQLite / PostgreSQL
                                                                  │
                                             Cache (optional) ────┴──────────► Redis / in-process
```

### 2. Database Layer - Hybrid Architecture

#### PostgreSQL (Primary Database)
- **Purpose**: Persistent data storage and primary data source
- **Connection**: `postgres:5432`
- **Database**: `wiregate`
- **User**: `wiregate_user`
- **Features**:
  - ACID compliance
  - Complex queries and transactions
  - Data integrity and constraints
  - Connection pooling

#### Redis (Cache Layer)
- **Purpose**: High-performance caching and session storage
- **Connection**: `redis:6379`
- **Database**: `0`
- **Password**: `wiregate_redis_password`
- **Features**:
  - In-memory storage
  - TTL-based expiration
  - Cache invalidation strategies
  - AOF persistence

### 3. Data Structure

#### PostgreSQL Tables
```sql
-- Main peers table for each configuration
{config_name}:
  - id (VARCHAR PRIMARY KEY)
  - private_key (TEXT)
  - DNS (TEXT)
  - endpoint_allowed_ip (TEXT)
  - name (TEXT)
  - total_receive (REAL)
  - total_sent (REAL)
  - total_data (REAL)
  - endpoint (TEXT)
  - status (TEXT)
  - latest_handshake (TEXT)
  - allowed_ip (TEXT)
  - cumu_receive (REAL)
  - cumu_sent (REAL)
  - cumu_data (REAL)
  - traffic (TEXT)
  - mtu (INTEGER)
  - keepalive (INTEGER)
  - remote_endpoint (TEXT)
  - preshared_key (TEXT)
  - address_v4 (TEXT)
  - address_v6 (TEXT)
  - upload_rate_limit (INTEGER DEFAULT 0)
  - download_rate_limit (INTEGER DEFAULT 0)
  - scheduler_type (TEXT DEFAULT 'htb')

-- Additional tables per configuration
{config_name}_restrict_access  -- Restricted peers
{config_name}_transfer         -- Transfer history
{config_name}_deleted          -- Deleted-peer tombstones
{config_name}_cps_metrics      -- CPS adaptation samples

-- System tables
PeerJobs / PeerJobLogs         -- Scheduled jobs and execution logs
DashboardAPIKeys               -- API key management (unquoted in PostgreSQL)
PeerShareLinks                 -- Share-link tokens and expiry
brute_force_attempts           -- Login lockout counters
tlspipe_routes / wgtcptunnel_routes / cloudflare_tunnels
```

#### Redis Cache Keys
```
wiregate:cache:{table_name}:{record_id}  -- Individual record cache
wiregate:cache:{table_name}              -- Table-level cache
```

## Data Flow Patterns

### Read Operations
```
API handler → Store/PeerRepository → optional cache lookup
                                           │
                                           ├─ hit ──► return cached value
                                           │
                                           └─ miss ─► SQLx query (SQLite/PostgreSQL)
                                                        │
                                                        └─► cache populated ─► return value
```

### Write Operations
```
API handler → Store/PeerRepository → SQLx write (SQLite/PostgreSQL)
                                           │
                                           └─► cache entries invalidated
```

Repositories translate the API-facing camel-case column names to each backend's
real schema. PostgreSQL folds unquoted identifiers to lowercase, so `select_expression`
aliases them back; SQLite and PostgreSQL booleans/timestamps are normalized in the
same layer.

## Upgrade and Mode Changes

### V2 database upgrade (in place)

`Store::connect` runs an additive bootstrap on startup:

1. Create missing fixed tables (jobs, API keys, settings, sessions, share links,
   snapshots, and related dashboard state).
2. Add missing columns to existing fixed tables.
3. Create the dynamic tables for each configuration:
   `{config_name}`, `{config_name}_restrict_access`, `{config_name}_transfer`,
   `{config_name}_deleted`, and `{config_name}_cps_metrics`.

It never drops or rewrites existing rows. The golden test
`upgrades_v2_sqlite_database_without_losing_rows` in `wiregate-store/src/db.rs`
loads the captured V2 schema, inserts legacy peer/job/API-key rows, reopens the
database through the current store, and verifies all rows survive.

### Switching between simple and scale mode

The storage backend is selected at startup from `DASHBOARD_TYPE` and the
PostgreSQL/Redis settings. WireGate 3.0 does **not** automatically convert a
SQLite database into PostgreSQL (or the reverse). To change modes, export the
configuration and peer data, start the new backend, and import it through the
normal configuration/peer APIs. Keep the old database volume until the new
deployment is verified.

## Configuration

### Environment Variables

#### PostgreSQL Configuration
```bash
POSTGRES_HOST=postgres
POSTGRES_PORT=5432
POSTGRES_DB=wiregate
POSTGRES_USER=wiregate_user
POSTGRES_PASSWORD=wiregate_postgres_password
POSTGRES_SSL_MODE=disable
```

#### Redis Configuration
```bash
REDIS_HOST=redis
REDIS_PORT=6379
REDIS_DB=0
REDIS_PASSWORD=wiregate_redis_password
```

#### Application Configuration
```bash
DASHBOARD_MODE=production
MIGRATION_MODE=auto
```

### Docker Configuration

#### PostgreSQL Container
```yaml
postgres:
  image: postgres:15-alpine
  container_name: wiregate-postgres
  hostname: postgres
  restart: unless-stopped
  environment:
    POSTGRES_DB: wiregate
    POSTGRES_USER: wiregate_user
    POSTGRES_PASSWORD: wiregate_postgres_password
  volumes:
    - postgres_data:/var/lib/postgresql/data
    - ./configs/postgres/postgresql.conf:/etc/postgresql/postgresql.conf:ro
    - ./configs/postgres/init.sql:/docker-entrypoint-initdb.d/init.sql:ro
  healthcheck:
    test: ["CMD-SHELL", "pg_isready -U wiregate_user -d wiregate"]
    interval: 10s
    timeout: 5s
    retries: 3
```

#### Redis Container
```yaml
redis:
  image: redis:7-alpine
  container_name: wiregate-redis
  hostname: redis
  restart: unless-stopped
  command: redis-server /usr/local/etc/redis/redis.conf
  volumes:
    - ./configs/redis/redis.conf:/usr/local/etc/redis/redis.conf:ro
  healthcheck:
    test: ["CMD", "redis-cli", "-a", "wiregate_redis_password", "ping"]
    interval: 10s
    timeout: 5s
    retries: 3
```

## API Endpoints

### Database Management
- `GET /api/database/config` - Get database configuration
- `POST /api/database/config` - Update database configuration
- `GET /api/database/stats` - Get database statistics
- `POST /api/database/test` - Test database connections

### Cache Management
- `POST /api/database/clear-cache` - Clear the cache layer

### Health Monitoring
- `GET /api/health` - System health status

## Performance Features

### Caching Strategy
- **Cache-First**: Check Redis before PostgreSQL
- **TTL Management**: Configurable cache expiration (default: 300 seconds)
- **Cache Invalidation**: Automatic cache clearing on data updates
- **Selective Caching**: Cache frequently accessed data only

### Connection Management
- **Connection Pooling**: Reuse database connections
- **Auto-commit**: Enable for better performance
- **Health Checks**: Monitor connection status
- **Graceful Degradation**: Continue operation if cache fails

### Query Optimization
- **Indexed Queries**: Optimized database indexes
- **Batch Operations**: Efficient bulk data operations
- **Query Caching**: Cache query results in Redis
- **Connection Reuse**: Minimize connection overhead

## Monitoring and Maintenance

### Health Checks
- **PostgreSQL**: `pg_isready` command
- **Redis**: `redis-cli ping` command
- **Interval**: 10 seconds
- **Timeout**: 5 seconds
- **Retries**: 3 attempts

### Logging
- **Database Operations**: All database operations logged
- **Error Handling**: Comprehensive error logging
- **Performance Metrics**: Query execution times

### Backup Strategy
- **PostgreSQL**: Automated database backups
- **Redis**: AOF persistence and RDB snapshots
- **Configuration**: Version-controlled config files
- **Schema Compatibility**: Additive bootstrap keeps V2 rows readable across upgrades

## Security Considerations

### Authentication
- **Database Users**: Dedicated users with minimal privileges
- **Password Security**: Strong, unique passwords
- **Connection Encryption**: SSL/TLS support (configurable)

### Access Control
- **Network Isolation**: Private Docker networks
- **Port Restrictions**: Limited external access
- **User Permissions**: Principle of least privilege

### Data Protection
- **Encryption at Rest**: Database-level encryption
- **Encryption in Transit**: SSL/TLS connections
- **Sensitive Data**: Secure handling of passwords and keys

## Troubleshooting

### Common Issues
1. **Connection Failures**: Check network connectivity and credentials
2. **Upgrade Errors**: Verify SQLite file integrity and permissions
3. **Cache Issues**: Clear Redis cache or restart Redis container
4. **Performance Problems**: Check query optimization and cache hit rates

### Diagnostic Commands
```bash
# Test PostgreSQL connection
pg_isready -h postgres -p 5432 -U wiregate_user -d wiregate

# Test Redis connection
redis-cli -h redis -p 6379 -a wiregate_redis_password ping

# Inspect the schema version/tables
curl http://localhost:10086/api/database/stats

# Clear cache
curl -X POST http://localhost:10086/api/database/clear-cache
```

## Future Enhancements

### Planned Features
- **Redis Clustering**: High availability setup
- **Read Replicas**: PostgreSQL read replicas for scaling
- **Advanced Caching**: More sophisticated cache strategies
- **Monitoring Integration**: Prometheus/Grafana integration
- **Backup Automation**: Automated backup scheduling

### Performance Improvements
- **Query Optimization**: Advanced query tuning
- **Index Optimization**: Better indexing strategies
- **Connection Pooling**: Enhanced connection management
- **Cache Warming**: Proactive cache population

---

*This document is maintained as part of the WireGate project. For updates or questions, please refer to the project repository.*
