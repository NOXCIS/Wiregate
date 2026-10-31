// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Per-socket tuning. Mirrors `utils.hpp` (`socket_optimize_for_tunnel`,
//! `socket_set_keep_alive_idle`) from the C++ implementation:
//!
//! - `TCP_NODELAY`: disables Nagle; critical for UDP-over-TCP throughput.
//! - `SO_SNDBUF` / `SO_RCVBUF` bumped to 2 MiB with a 1 MiB fallback.
//! - `SO_KEEPALIVE` + `TCP_KEEPIDLE` when a keep-alive idle time is
//!   configured on the CLI.
//! - `SO_LINGER (true, 0)` along with keep-alive to force fast teardown on
//!   unexpected disconnects (matches `tcp2udp.cpp:128`).

use std::io;
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
use tracing::{debug, warn};

const BUF_PREFERRED: usize = 2 * 1024 * 1024; // 2 MiB
const BUF_FALLBACK: usize = 1024 * 1024; // 1 MiB

/// Apply the full UDP-over-TCP tuning package to a connected or accepted
/// TCP stream. Never fails fatally; warns on the unusual cases.
pub fn optimize_tcp_stream(stream: &TcpStream, keep_alive_idle: Option<u32>) {
    let sock = SockRef::from(stream);
    apply_tcp_tuning(&sock, keep_alive_idle);
}

/// Pre-connect variant (used for outgoing client connections which are
/// created from a `TcpSocket`).
pub fn optimize_tcp_socket(socket: &TcpSocket, keep_alive_idle: Option<u32>) {
    let sock = SockRef::from(socket);
    apply_tcp_tuning(&sock, keep_alive_idle);
}

fn apply_tcp_tuning(sock: &SockRef<'_>, keep_alive_idle: Option<u32>) {
    if let Err(e) = sock.set_nodelay(true) {
        warn!("TCP_NODELAY: {e}");
    }
    set_send_buffer(sock);
    set_recv_buffer(sock);

    match keep_alive_idle {
        Some(idle) if idle > 0 => {
            let ka = TcpKeepalive::new().with_time(Duration::from_secs(idle.into()));
            if let Err(e) = sock.set_tcp_keepalive(&ka) {
                warn!("TCP_KEEPIDLE={idle}: {e}");
            }
            if let Err(e) = sock.set_keepalive(true) {
                warn!("SO_KEEPALIVE: {e}");
            }
            if let Err(e) = sock.set_linger(Some(Duration::ZERO)) {
                warn!("SO_LINGER=0: {e}");
            }
        }
        _ => {}
    }
}

fn set_send_buffer(sock: &SockRef<'_>) {
    if sock.set_send_buffer_size(BUF_PREFERRED).is_err() {
        if let Err(e) = sock.set_send_buffer_size(BUF_FALLBACK) {
            debug!("SO_SNDBUF fallback also failed: {e}");
        }
    }
}

fn set_recv_buffer(sock: &SockRef<'_>) {
    if sock.set_recv_buffer_size(BUF_PREFERRED).is_err() {
        if let Err(e) = sock.set_recv_buffer_size(BUF_FALLBACK) {
            debug!("SO_RCVBUF fallback also failed: {e}");
        }
    }
}

/// Size up the UDP socket's receive buffer to 1 MiB, matching
/// `udp2tcp::run()` in the C++ implementation. This reduces packet drops
/// during bursts from WireGuard.
pub fn optimize_udp_socket(sock: &UdpSocket) -> io::Result<()> {
    let raw = SockRef::from(sock);
    if let Err(e) = raw.set_recv_buffer_size(BUF_FALLBACK) {
        debug!("UDP SO_RCVBUF 1MB failed: {e}");
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn optimize_tcp_stream_is_noop_safe() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connect = tokio::spawn(async move { TcpStream::connect(addr).await.unwrap() });
        let (stream, _) = listener.accept().await.unwrap();
        let client = connect.await.unwrap();

        optimize_tcp_stream(&stream, Some(60));
        optimize_tcp_stream(&client, None);
    }

    #[tokio::test]
    async fn optimize_udp_socket_succeeds() {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        optimize_udp_socket(&sock).unwrap();
    }
}
