<!--
SPDX-FileCopyrightText: 2023-2025 Arkadiusz Bokowy and contributors
SPDX-License-Identifier: MIT
-->

# WireGuard TCP tunneling

[![REUSE status](https://api.reuse.software/badge/github.com/arkq/wg-tcp-tunnel)](https://api.reuse.software/info/github.com/arkq/wg-tcp-tunnel)

## About

This project is a simple UDP-over-TCP tunneling. The main purpose of it is to
allow [WireGuard](https://www.wireguard.com/) to work over TCP.

```mermaid
flowchart RL
  subgraph "Peer B (client)"
    A[WireGuard] <--UDP--> B[TCP2UDP]
  end
  B --TCP--> C
  subgraph "Peer A (server)"
    C[UDP2TCP] <--UDP--> D[WireGuard]
  end
```

## Installation

### Dependencies

This project is based on [Boost.Asio](https://www.boost.org/), so in order to
build it you need to have Boost installed. Also, you need to have CMake and a
C++ compiler that supports C++17.

On Debian-based systems all dependencies can be installed by running:

```sh
sudo apt install \
  libboost-dev libboost-log-dev libboost-program-options-dev libssl-dev \
  cmake g++
```

On [Termux](https://termux.dev/), one can get all dependencies by running:

```sh
pkg install \
  boost boost-headers openssl \
  cmake clang
```

### Building

```sh
cmake -S . -B build \
  -DCMAKE_BUILD_TYPE=Release \
  -DENABLE_RUNIT=ON \
  -DWGTT_RUNIT_ARGS="-U 127.0.0.1:51820 --ngrok-dst-tcp-endpoint uri=tcp:.*" \
  -DENABLE_SYSTEMD=ON \
  -DWGTT_SYSTEMD_ARGS="-v -T 0.0.0.0:51820 -u 127.0.0.1:51820" \
  -DENABLE_WEBSOCKET=ON \
  -DENABLE_NGROK=ON
cmake --build build
sudo cmake --install build
```

## Usage

### Server Side

On the server side (the side that has a public IP address) you can run the
`wg-tcp-tunnel` as follows:

```sh
wg-tcp-tunnel --src-tcp=0.0.0.0:51820 --dst-udp=127.0.0.1:51820
```

This will tell the `wg-tcp-tunnel` to listen on all interfaces on port 51820
for TCP connections and forward them to the local WireGuard instance. This
repository contains a [systemd](https://systemd.io/) service file that can be
used to run the `wg-tcp-tunnel` as a service. By default, that service will
do exactly the same as the command above.

### Client Side

On the client side one can run the `wg-tcp-tunnel` as follows:

```sh
wg-tcp-tunnel --src-udp=127.0.0.1:51822 --dst-tcp=<SERVER-IP>:51820
```

This will tell the `wg-tcp-tunnel` to listen on the loopback interface on port
51822 for UDP connections and forward them to the server's public IP address
over TCP. Then in the WireGuard configuration file one needs to specify the
peer's endpoint address as `Endpoint = 127.0.0.1:51822`. Simple as that.

When configured with `-DENABLE_NGROK=ON`, the `wg-tcp-tunnel` also provides
support for getting NGROK endpoint and using it as a destination address. In
order to use this feature, one needs to specify the `--ngrok-api-key=KEY` and
`--ngrok-dst-tcp-endpoint=ENDPOINT` options. For more information about these
options, please refer to the `--help` output.

On Termux, the `wg-tcp-tunnel` can be run as a service using the
[termux-services](https://wiki.termux.com/wiki/Termux-services) package. In
order to automatically install the "wg-tcp-tunnel" service, configure the
project with `-DENABLE_RUNIT=ON`. For `wg-tcp-tunnel` command line arguments
customization use the `-DWGTT_RUNIT_ARGS="..."` option.

## Performance Tuning

### Multithreading (Default)

By default, `wg-tcp-tunnel` uses multiple worker threads to fully utilize
multi-core CPUs. The number of threads defaults to the number of CPU cores
detected on the system.

**Environment Variables:**

- `WG_TCP_TUNNEL_THREADS`: Override the number of worker threads.
  - Set to `1` to force single-threaded mode (backward compatible).
  - Set to a specific number (e.g., `4`) to use that many threads.
  - Default: Auto-detect CPU count.

- `WG_TCP_TUNNEL_CPU_AFFINITY` (Linux only): Pin threads to specific CPU cores.
  - Format: Comma-separated list of CPU numbers (e.g., `0,2,4,6`).
  - When set, threads are pinned to the specified CPUs in round-robin fashion.
  - Useful for NUMA-aware deployments or isolating tunnel traffic to specific cores.

**Examples:**

```bash
# Use 4 threads explicitly
export WG_TCP_TUNNEL_THREADS=4
wg-tcp-tunnel --src-tcp=0.0.0.0:51820 --dst-udp=127.0.0.1:51820

# Force single-threaded mode (backward compatible)
export WG_TCP_TUNNEL_THREADS=1
wg-tcp-tunnel --src-tcp=0.0.0.0:51820 --dst-udp=127.0.0.1:51820

# Pin threads to specific CPUs (Linux)
export WG_TCP_TUNNEL_THREADS=4
export WG_TCP_TUNNEL_CPU_AFFINITY=0,2,4,6
wg-tcp-tunnel --src-tcp=0.0.0.0:51820 --dst-udp=127.0.0.1:51820
```

### Other Performance Settings

- `MAX_CONNECTIONS`: Maximum concurrent TCP connections per UDP source (default: 100).
- `MAX_QUEUE_SIZE`: Maximum packet queue size for buffering (default: 1000).

## License

This project is licensed under the MIT license. See the [LICENSE](LICENSE) file
for details.
