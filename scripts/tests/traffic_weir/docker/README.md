# Traffic-Weir Docker Test Rig

A comprehensive Docker-based test environment for testing `traffic-weir` rate limiting functionality on WireGuard interfaces.

## Overview

This test rig provides:

- **WireGuard Server Container**: Runs WireGuard with `traffic-weir` for rate limiting
- **WireGuard Client Containers**: Multiple clients for multi-peer testing
- **Test Runner Container**: Automated test execution with result collection
- **Shared Volumes**: Key exchange and result storage

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                    Docker Network                            │
│  ┌─────────────────┐    ┌─────────────────┐                 │
│  │     Server      │    │    Client 1     │                 │
│  │  (traffic-weir) │◄───│  (WireGuard)    │                 │
│  │   WG: 10.0.0.1  │    │   WG: 10.0.0.2  │                 │
│  │   Port: 51820   │    └─────────────────┘                 │
│  │                 │    ┌─────────────────┐                 │
│  │                 │◄───│    Client 2     │                 │
│  │                 │    │   WG: 10.0.0.3  │                 │
│  │                 │    └─────────────────┘                 │
│  │                 │    ┌─────────────────┐                 │
│  │                 │◄───│    Client 3     │                 │
│  │                 │    │   WG: 10.0.0.4  │                 │
│  └─────────────────┘    └─────────────────┘                 │
│           │                                                  │
│           ▼                                                  │
│  ┌─────────────────┐                                        │
│  │   Test Runner   │                                        │
│  │ (iperf3, tests) │                                        │
│  └─────────────────┘                                        │
└─────────────────────────────────────────────────────────────┘
```

## Quick Start

### Prerequisites

- Docker and Docker Compose
- Host kernel with WireGuard support (or Docker containers with WireGuard userspace)
- Sufficient permissions to run privileged containers

### Basic Test (Single Client)

```bash
cd wiregate-server/scripts/tests/traffic_weir

# Build and start basic setup
docker-compose -f docker/docker-compose.yml up --build

# In another terminal, run a simple test
docker exec traffic-weir-server traffic-weir -interface wg0 -nuke
```

### Comprehensive Tests (Multiple Clients)

```bash
# Build all containers
docker-compose -f docker/docker-compose.test.yml build

# Run rate limiting tests
docker-compose -f docker/docker-compose.test.yml --profile rate-limits up

# Run multi-peer tests
docker-compose -f docker/docker-compose.test.yml --profile multi-peer up

# Run scheduler tests
docker-compose -f docker/docker-compose.test.yml --profile schedulers up

# Run all tests
docker-compose -f docker/docker-compose.test.yml --profile all up
```

### Interactive Debugging

```bash
# Start containers with debug shell
docker-compose -f docker/docker-compose.test.yml --profile shell up -d

# Access the shell
docker exec -it traffic-weir-shell bash

# Run tests manually
/test-rate-limits.sh
/test-multi-peer.sh
/test-schedulers.sh
```

## Test Suites

### 1. Rate Limiting Tests (`test-rate-limits.sh`)

Tests basic rate limiting functionality:

- Basic connectivity
- Baseline bandwidth measurement
- Download rate limiting
- Upload rate limiting
- Bidirectional rate limiting
- Rate limit removal
- Low rate accuracy
- Interface cleanup (nuke)

### 2. Multi-Peer Tests (`test-multi-peer.sh`)

Tests concurrent peer management:

- All peers connectivity
- Different rates per peer
- Peer isolation (one peer's limit doesn't affect others)
- Concurrent rate limit application
- Selective rate limit removal
- Adding peers with existing limits
- Nuke removes all limits

### 3. Scheduler Tests (`test-schedulers.sh`)

Tests different traffic schedulers:

- HTB scheduler
- HFSC scheduler
- CAKE scheduler
- Scheduler switching
- Scheduler accuracy comparison
- Bidirectional with HTB
- Bidirectional with HFSC

## Configuration

### Environment Variables

#### Server Container

| Variable | Default | Description |
|----------|---------|-------------|
| `WG_INTERFACE` | `wg0` | WireGuard interface name |
| `WG_LISTEN_PORT` | `51820` | WireGuard UDP port |
| `WG_SERVER_IP` | `10.0.0.1` | Server IP in WireGuard subnet |
| `NUM_PEERS` | `1` | Number of peers to expect |
| `WG_KEYS_DIR` | `/wg-keys` | Directory for key exchange |

#### Client Container

| Variable | Default | Description |
|----------|---------|-------------|
| `WG_INTERFACE` | `wg0` | WireGuard interface name |
| `WG_CLIENT_IP` | `10.0.0.2` | Client IP in WireGuard subnet |
| `WG_SERVER_IP` | `10.0.0.1` | Server IP to connect to |
| `WG_SERVER_ENDPOINT` | `server:51820` | Server endpoint (host:port) |
| `CLIENT_ID` | `1` | Client identifier |
| `WG_KEYS_DIR` | `/wg-keys` | Directory for key exchange |

#### Test Runner

| Variable | Default | Description |
|----------|---------|-------------|
| `SERVER_CONTAINER` | `traffic-weir-server` | Server container name |
| `CLIENT_CONTAINER` | `traffic-weir-client-1` | Client container name |
| `WG_INTERFACE` | `wg0` | WireGuard interface name |
| `RESULTS_DIR` | `/results` | Directory for test results |
| `IPERF_DURATION` | `10` | iperf3 test duration in seconds |
| `NUM_PEERS` | `3` | Number of peers for multi-peer tests |

## File Structure

```
docker/
├── Dockerfile.weir          # Builds traffic-weir binary
├── Dockerfile.server        # WireGuard server container
├── Dockerfile.client        # WireGuard client container
├── Dockerfile.tester        # Test runner container
├── docker-compose.yml       # Basic single-client setup
├── docker-compose.test.yml  # Comprehensive multi-client testing
├── entrypoint-server.sh     # Server startup orchestration
├── entrypoint-client.sh     # Client startup orchestration
├── wg-setup-server.sh       # WireGuard server configuration
├── wg-setup-client.sh       # WireGuard client configuration
├── test-rate-limits.sh      # Rate limiting test suite
├── test-multi-peer.sh       # Multi-peer test suite
├── test-schedulers.sh       # Scheduler test suite
└── README.md                # This file
```

## Troubleshooting

### WireGuard Interface Fails to Start

**Symptom**: Container fails with "RTNETLINK answers: Operation not permitted"

**Solution**: Ensure containers are running with proper capabilities:
```yaml
cap_add:
  - NET_ADMIN
  - SYS_MODULE
```

### Containers Can't See Each Other

**Symptom**: Client can't ping server IP

**Check**:
1. Verify Docker network is created: `docker network ls`
2. Check container IPs: `docker inspect <container> | grep IPAddress`
3. Verify WireGuard is up: `docker exec <container> wg show`

### Rate Limits Not Applied

**Symptom**: Bandwidth tests show unlimited throughput

**Check**:
1. Verify traffic-weir ran successfully: `docker exec traffic-weir-server traffic-weir --help`
2. Check tc qdisc: `docker exec traffic-weir-server tc qdisc show dev wg0`
3. Check logs: `docker logs traffic-weir-server`

### Key Exchange Timeout

**Symptom**: "Timeout waiting for client/server public key"

**Solution**: 
1. Ensure shared volume is mounted correctly
2. Check volume permissions
3. Increase timeout in environment variables

### iperf3 Connection Refused

**Symptom**: "iperf3: error - unable to connect"

**Check**:
1. Verify iperf3 server is running: `docker exec traffic-weir-server pgrep iperf3`
2. Check WireGuard tunnel is established
3. Wait longer for tunnel to establish

## Viewing Results

Test results are saved as JSON files in the `/results` volume:

```bash
# List results
docker run --rm -v traffic_weir_results:/results alpine ls -la /results

# View a result file
docker run --rm -v traffic_weir_results:/results alpine cat /results/rate_limits_*.json

# Copy results to host
docker cp traffic-weir-tester-rate-limits:/results ./test-results/
```

## Cleaning Up

```bash
# Stop and remove containers
docker-compose -f docker/docker-compose.test.yml down

# Remove volumes (clears keys and results)
docker-compose -f docker/docker-compose.test.yml down -v

# Remove images
docker-compose -f docker/docker-compose.test.yml down --rmi all
```

## Advanced Usage

### Running Tests in Server Container

You can run tests directly on the server if docker socket is not available:

```bash
docker exec -it traffic-weir-server bash

# Set environment variable to run locally
export IN_SERVER_CONTAINER=1
export SERVER_WG_IP=10.0.0.1
export CLIENT_WG_IP=10.0.0.2
export WG_INTERFACE=wg0

# Run traffic-weir commands directly
traffic-weir -interface wg0 -peer <PEER_KEY> -upload-rate 5000 -download-rate 10000 -protocol wg -allowed-ips 10.0.0.2 -scheduler htb

# Check qdisc
tc qdisc show dev wg0
tc class show dev wg0
tc filter show dev wg0
```

### Custom Rate Limit Testing

```bash
# Apply rate limit
docker exec traffic-weir-server traffic-weir \
  -interface wg0 \
  -peer "<PEER_PUBLIC_KEY>" \
  -upload-rate 5000 \
  -download-rate 10000 \
  -scheduler htb \
  -protocol wg \
  -allowed-ips 10.0.0.2

# Test bandwidth from client
docker exec traffic-weir-client-1 iperf3 -c 10.0.0.1 -t 10 -R

# Remove rate limit
docker exec traffic-weir-server traffic-weir \
  -interface wg0 \
  -peer "<PEER_PUBLIC_KEY>" \
  -remove \
  -protocol wg \
  -allowed-ips 10.0.0.2
```

### Testing Different Schedulers

```bash
# Test with HTB
docker exec traffic-weir-server traffic-weir -interface wg0 -nuke
docker exec traffic-weir-server traffic-weir ... -scheduler htb

# Test with HFSC
docker exec traffic-weir-server traffic-weir -interface wg0 -nuke
docker exec traffic-weir-server traffic-weir ... -scheduler hfsc

# Test with CAKE
docker exec traffic-weir-server traffic-weir -interface wg0 -nuke
docker exec traffic-weir-server traffic-weir ... -scheduler cake
```

## Contributing

When adding new tests:

1. Add test function in appropriate test script
2. Follow naming convention: `test_<feature_name>()`
3. Use `add_test_result()` to record results
4. Update this README with new test descriptions
