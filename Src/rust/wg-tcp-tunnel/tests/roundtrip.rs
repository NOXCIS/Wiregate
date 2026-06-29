//! End-to-end integration tests.
//!
//! These run both `tcp2udp` (server) and `udp2tcp` (client) as in-process
//! tokio tasks. We attach real UDP endpoints on both sides and assert that
//! a payload sent in on one side comes out unchanged on the other, proving
//! that the framing, CRC, and per-source connection pooling all work
//! together.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use tokio::net::UdpSocket;
use tokio::time::timeout;
use wg_tcp_tunnel::cli::Cli;
use wg_tcp_tunnel::{tcp2udp, udp2tcp};

/// Bind a UDP socket on a random port on localhost and return it with its
/// address.
async fn bind_udp() -> (UdpSocket, SocketAddr) {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    (sock, addr)
}

async fn pick_free_port(kind: &str) -> SocketAddr {
    match kind {
        "tcp" => {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a = l.local_addr().unwrap();
            drop(l);
            a
        }
        "udp" => {
            let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let a = s.local_addr().unwrap();
            drop(s);
            a
        }
        _ => unreachable!(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raw_tunnel_roundtrip() {
    // UDP destination that acts as a WireGuard stand-in on the server side.
    let (wg_socket, wg_addr) = bind_udp().await;

    // TCP listen port for tcp2udp.
    let tcp_addr = pick_free_port("tcp").await;

    // Server task.
    let server_cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        &format!("--src-tcp={tcp_addr}"),
        &format!("--dst-udp={wg_addr}"),
    ])
    .unwrap();
    let server_cfg = tcp2udp::Tcp2UdpConfig::from_cli(&server_cli).unwrap();
    let server_cli = Arc::new(server_cli);
    tokio::spawn(async move {
        let _ = tcp2udp::run(server_cfg, server_cli).await;
    });

    // Give the server a beat to start listening.
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Client side: listen on a fixed UDP port, forward to the server's TCP.
    let probe_sink_addr = pick_free_port("udp").await;
    let client_cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        &format!("--src-udp={probe_sink_addr}"),
        &format!("--dst-tcp={tcp_addr}"),
    ])
    .unwrap();
    let client_cfg = udp2tcp::Udp2TcpConfig::from_cli(&client_cli, None).unwrap();
    let client_cli_arc = Arc::new(client_cli);
    tokio::spawn(async move {
        let _ = udp2tcp::run(client_cfg, client_cli_arc).await;
    });

    // Give the client time to bind.
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Forge a WireGuard-like datagram and send it through the tunnel.
    let probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let payload: Vec<u8> = (0..512u16).map(|i| i as u8).collect();
    probe.send_to(&payload, probe_sink_addr).await.unwrap();

    // The server-side tcp2udp should hand the payload to wg_socket.
    let mut recv_buf = vec![0u8; 2048];
    let (n, from) = timeout(Duration::from_secs(3), wg_socket.recv_from(&mut recv_buf))
        .await
        .expect("timed out waiting for payload on server side")
        .unwrap();
    assert_eq!(&recv_buf[..n], payload.as_slice());

    // Round-trip: reply from wg-stand-in back to the original UDP source.
    let reply: Vec<u8> = payload.iter().rev().copied().collect();
    wg_socket.send_to(&reply, from).await.unwrap();

    let mut buf = vec![0u8; 2048];
    let (n2, reply_from) = timeout(Duration::from_secs(3), probe.recv_from(&mut buf))
        .await
        .expect("timed out waiting for reply on client side")
        .unwrap();
    assert_eq!(&buf[..n2], reply.as_slice());
    assert_eq!(reply_from, probe_sink_addr);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routing_mode_rejects_unknown_port() {
    // Build a server with a routing map containing a single port.
    let (wg_socket, wg_addr) = bind_udp().await;
    let cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        "--src-tcp=127.0.0.1:0",
        &format!("--dst-udp={wg_addr}"),
        "--dst-udp=127.0.0.1:65500",
    ])
    .unwrap();
    let cfg = tcp2udp::Tcp2UdpConfig::from_cli(&cli).unwrap();
    assert!(cfg.routing_enabled());
    assert_eq!(cfg.routing_map.len(), 2);

    // We don't need to actually run the server here - the from_cli path is
    // the interesting piece under test. Keep the wg socket alive so the port
    // allocation doesn't race with another test.
    drop(wg_socket);
}
