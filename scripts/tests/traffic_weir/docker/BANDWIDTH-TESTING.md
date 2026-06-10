# Traffic-Weir Bandwidth Test Rig

Docker-based test environment for validating traffic-weir rate limiting with WireGuard and AmneziaWG.

## Overview

This test rig provides:

- **WireGuard + AmneziaWG** support for testing both protocols
- **Multiple client containers** for multi-peer isolation testing
- **Comprehensive bandwidth tests** with iperf3
- **Scheduler comparison** (HTB, HFSC, CAKE)
- **Rate limit accuracy validation** with configurable tolerance
- **Automated test reports** in Markdown and JSON formats

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                    Docker Network (172.30.0.0/16)           │
├─────────────────────────────────────────────────────────────┤
│                                                             │
│  ┌─────────────────────────────────────────────────┐        │
│  │              Server (172.30.0.10)               │        │
│  │  ┌─────────────┐  ┌─────────────┐               │        │
│  │  │    wg0      │  │    awg0     │               │        │
│  │  │ 10.0.0.1    │  │ 10.1.0.1    │               │        │
│  │  │ :51820/udp  │  │ :51830/udp  │               │        │
│  │  └─────────────┘  └─────────────┘               │        │
│  │  traffic-weir + iperf3                          │        │
│  └─────────────────────────────────────────────────┘        │
│                                                             │
│  WireGuard Clients:          AmneziaWG Clients:             │
│  ┌──────────────────┐        ┌──────────────────┐           │
│  │ client-wg-1      │        │ client-awg-1     │           │
│  │ 172.30.0.11      │        │ 172.30.0.21      │           │
│  │ VPN: 10.0.0.2    │        │ VPN: 10.1.0.2    │           │
│  └──────────────────┘        └──────────────────┘           │
│  ┌──────────────────┐        ┌──────────────────┐           │
│  │ client-wg-2      │        │ client-awg-2     │           │
│  │ 172.30.0.12      │        │ 172.30.0.22      │           │
│  │ VPN: 10.0.0.3    │        │ VPN: 10.1.0.3    │           │
│  └──────────────────┘        └──────────────────┘           │
│  (+ client-wg-3, client-wg-4)                               │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

## Quick Start

### WireGuard-Only Tests

```bash
cd wiregate-server/scripts/tests/traffic_weir/docker

# Build and run basic WireGuard test environment
docker-compose -f docker-compose.bandwidth-test.yml up --build

# Run rate limiting tests
docker-compose -f docker-compose.bandwidth-test.yml --profile rate-limits up --build
```

### With AmneziaWG Tests

```bash
# Set protocols to include both WG and AWG
PROTOCOLS=both docker-compose -f docker-compose.bandwidth-test.yml --profile awg up --build
```

### Full Bandwidth Test Suite

```bash
# Run comprehensive bandwidth test suite
docker-compose -f docker-compose.bandwidth-test.yml --profile bandwidth-tests up --build

# Run all tests (all profiles)
docker-compose -f docker-compose.bandwidth-test.yml --profile all up --build
```

### Interactive Debugging

```bash
# Start containers in background with shell access
docker-compose -f docker-compose.bandwidth-test.yml --profile shell up -d

# Access shell container
docker exec -it traffic-weir-shell /bin/bash

# Inside shell container, you can:
# - Run traffic-weir commands on server
docker exec traffic-weir-bw-server traffic-weir -interface wg0 -nuke

# - Run iperf3 tests
docker exec traffic-weir-client-wg-1 iperf3 -c 10.0.0.1 -t 5

# - Apply rate limits
docker exec traffic-weir-bw-server traffic-weir -interface wg0 \
    -peer "$(cat /wg-keys/wg0-peer1.info | cut -d: -f1)" \
    -upload-rate 5000 -download-rate 10000 \
    -scheduler htb -protocol wg \
    -allowed-ips 10.0.0.2
```

## Test Profiles

| Profile | Description |
|---------|-------------|
| `rate-limits` | Basic single-peer rate limiting tests |
| `multi-peer` | Multi-peer isolation and concurrent tests |
| `schedulers` | HTB, HFSC, and CAKE scheduler comparison |
| `bandwidth-tests` | Full bandwidth test suite |
| `awg` | Include AmneziaWG clients |
| `shell` | Interactive debugging environment |
| `all` | Run all test profiles |

## Configuration

### Environment Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `PROTOCOLS` | `wg` | Protocols to test: `wg`, `awg`, or `both` |
| `IPERF_DURATION` | `10` | Duration of each iperf3 test in seconds |
| `TEST_TOLERANCE` | `25` | Acceptable deviation from expected rate (%) |

### Example with Custom Settings

```bash
PROTOCOLS=both IPERF_DURATION=15 TEST_TOLERANCE=20 \
    docker-compose -f docker-compose.bandwidth-test.yml --profile bandwidth-tests up --build
```

## Test Results

Results are saved to the `results` volume:

- **Markdown Report**: `bandwidth_test_report_YYYYMMDD_HHMMSS.md`
- **JSON Results**: `bandwidth_test_results_YYYYMMDD_HHMMSS.json`

### Viewing Results

```bash
# Copy results from container
docker cp traffic-weir-tester-bandwidth:/results/. ./test-results/

# Or access via volume
docker run --rm -v traffic_weir_results:/results alpine cat /results/bandwidth_test_report_*.md
```

## Test Scenarios

### 1. Baseline Test
Measures unrestricted bandwidth to establish baseline performance.

### 2. Rate Limit Accuracy
Tests various rate limits (1, 2, 5, 10, 20 Mbps) and validates accuracy within tolerance.

### 3. Scheduler Comparison
Compares HTB, HFSC, and CAKE schedulers for rate limiting accuracy.

### 4. Asymmetric Rates
Tests asymmetric upload/download limits (e.g., 1M up / 10M down).

### 5. Multi-Peer Isolation
Verifies that rate limits on one peer don't affect other peers.

## Directory Structure

```
docker/
├── docker-compose.bandwidth-test.yml  # Main test compose file
├── Dockerfile.bandwidth-server        # Server with traffic-weir + AWG
├── Dockerfile.bandwidth-client        # Client with WG + AWG
├── Dockerfile.bandwidth-tester        # Test runner container
├── test-bandwidth-suite.sh           # Comprehensive test script
├── test-rate-limits.sh               # Rate limit tests
├── test-multi-peer.sh                # Multi-peer tests
├── test-schedulers.sh                # Scheduler tests
├── scripts/
│   ├── server/
│   │   └── entrypoint.sh             # Server startup script
│   ├── client/
│   │   └── entrypoint.sh             # Client startup script
│   └── common/
│       ├── generate-keys.sh          # Key generation
│       ├── generate-awg-params.sh    # AWG parameter generation
│       ├── generate-config.sh        # Config generation
│       ├── bandwidth-test.py         # Python bandwidth test
│       └── rate-limit-validator.py   # Rate validation script
└── BANDWIDTH-TESTING.md              # This file
```

## Troubleshooting

### Containers Not Starting

```bash
# Check container logs
docker-compose -f docker-compose.bandwidth-test.yml logs server

# Verify WireGuard module is available
docker exec traffic-weir-bw-server wg show
```

### Rate Limits Not Working

```bash
# Check tc configuration on server
docker exec traffic-weir-bw-server tc qdisc show dev wg0
docker exec traffic-weir-bw-server tc class show dev wg0
docker exec traffic-weir-bw-server tc filter show dev wg0

# Nuke and reapply
docker exec traffic-weir-bw-server traffic-weir -interface wg0 -nuke
```

### AmneziaWG Issues

```bash
# Verify AWG binaries are available
docker exec traffic-weir-bw-server which awg awg-quick

# Check AWG parameters
docker exec traffic-weir-bw-server cat /wg-keys/awg-params.env
```

### Cleanup

```bash
# Stop all containers
docker-compose -f docker-compose.bandwidth-test.yml --profile all down

# Remove volumes
docker-compose -f docker-compose.bandwidth-test.yml down -v

# Full cleanup
docker-compose -f docker-compose.bandwidth-test.yml down -v --rmi local
```

## Related Files

- Original test setup: `docker-compose.test.yml`
- Basic docker setup: `docker-compose.yml`
- Main README: `README.md`
