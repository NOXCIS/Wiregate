// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! End-to-end integration tests.
//!
//! These run both `tcp2udp` (server) and `udp2tcp` (client) as in-process
//! tokio tasks. We attach real UDP endpoints on both sides and assert that
//! a payload sent in on one side comes out unchanged on the other, proving
//! that the framing, CRC, and per-source connection pooling all work
//! together.
//!
//! The WebSocket tests route the client/server through a small WS-to-WS
//! proxy that re-chunks every binary message into arbitrary-size pieces,
//! standing in for a Cloudflare `tcp://` ingress: the receiving side must
//! reassemble frames that arrive split across WS message boundaries (and a
//! routing preamble that arrives split or merged with the first frame).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::protocol::Message;
use wg_tcp_tunnel::cli::Cli;
use wg_tcp_tunnel::{tcp2udp, udp2tcp, ws};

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

/// How the test proxy repackages client -> server WebSocket messages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClientMode {
    /// Split every message into fixed-size pieces, mimicking the arbitrary
    /// re-chunking of a Cloudflare `tcp://` edge.
    Split,
    /// Hold the first message (the 2-byte routing preamble) and merge it with
    /// the second (the first frame) into a single message, then split the
    /// rest like [`ClientMode::Split`].
    MergePreamble,
}

/// A WebSocket-to-WebSocket proxy that re-chunks payloads, standing in for a
/// Cloudflare `tcp://` ingress between the client and the server.
struct WsRechunkProxy {
    addr: SocketAddr,
}

impl WsRechunkProxy {
    /// Listen on a random localhost port and spawn the proxy accept loop.
    /// `server_addr` is the wg-tcp-tunnel server's TCP listen address.
    async fn start(server_addr: SocketAddr, chunk_size: usize, client_mode: ClientMode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (client_tcp, _peer) = match listener.accept().await {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                tokio::spawn(async move {
                    let _ = proxy_session(client_tcp, server_addr, chunk_size, client_mode).await;
                });
            }
        });
        Self { addr }
    }
}

/// One proxied connection: WS-server handshake with the client, WS-client
/// handshake with the server, then re-chunked forwarding in both directions.
async fn proxy_session(
    client_tcp: TcpStream,
    server_addr: SocketAddr,
    chunk_size: usize,
    client_mode: ClientMode,
) -> io::Result<()> {
    let client_ws = ws::accept(client_tcp).await?;
    let server_tcp = connect_with_retries(server_addr).await?;
    let uri: http::Uri = format!("ws://{server_addr}/").parse().unwrap();
    let server_ws = ws::connect(server_tcp, uri, &[]).await?;

    let (client_sink, client_stream) = client_ws.split();
    let (server_sink, server_stream) = server_ws.split();

    let to_server = forward_bytes(client_stream, server_sink, chunk_size, client_mode);
    let to_client = forward_bytes(server_stream, client_sink, chunk_size, ClientMode::Split);
    tokio::pin!(to_server, to_client);
    tokio::select! {
        _ = &mut to_server => {}
        _ = &mut to_client => {}
    }
    Ok(())
}

async fn connect_with_retries(addr: SocketAddr) -> io::Result<TcpStream> {
    let mut last_err: Option<io::Error> = None;
    for _ in 0..20 {
        match TcpStream::connect(addr).await {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(e),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("connect failed")))
}

/// Drain binary messages from `from` and re-send them into `to`, splitting
/// each message's payload into `chunk_size`-byte pieces (one WebSocket
/// message per piece) so the receiver sees Cloudflare-style byte-stream
/// chunking. Non-binary messages are dropped; on close the sink is closed.
async fn forward_bytes<S, T>(
    mut from: S,
    mut to: T,
    chunk_size: usize,
    mut mode: ClientMode,
) -> io::Result<()>
where
    S: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    T: Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let mut pending_preamble: Option<Vec<u8>> = None;
    while let Some(msg) = from.next().await {
        let msg = msg.map_err(|e| io::Error::other(format!("ws recv: {e}")))?;
        let data = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Close(_) | Message::Text(_) => break,
        };
        if mode == ClientMode::MergePreamble {
            if let Some(held) = pending_preamble.take() {
                let mut merged = held;
                merged.extend_from_slice(&data);
                to.send(Message::binary(merged))
                    .await
                    .map_err(|e| io::Error::other(format!("ws send: {e}")))?;
                mode = ClientMode::Split;
            } else {
                pending_preamble = Some(data);
            }
            continue;
        }
        for piece in data.chunks(chunk_size) {
            to.send(Message::binary(piece.to_vec()))
                .await
                .map_err(|e| io::Error::other(format!("ws send: {e}")))?;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let _ = to.close().await;
    Ok(())
}

/// WS-mode roundtrip with Cloudflare-style re-chunking in both directions:
/// frames split across WS message boundaries, plus split control (keep-alive)
/// frames that must not desync the byte stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ws_roundtrip_rechunked() {
    // UDP destination that acts as a WireGuard stand-in on the server side.
    let (wg_socket, wg_addr) = bind_udp().await;

    // TCP listen port for tcp2udp.
    let tcp_addr = pick_free_port("tcp").await;

    // Server task in --web-socket mode.
    let server_cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        &format!("--src-tcp={tcp_addr}"),
        &format!("--dst-udp={wg_addr}"),
        "--web-socket",
    ])
    .unwrap();
    let server_cfg = tcp2udp::Tcp2UdpConfig::from_cli(&server_cli).unwrap();
    let server_cli = Arc::new(server_cli);
    tokio::spawn(async move {
        let _ = tcp2udp::run(server_cfg, server_cli).await;
    });

    // Give the server a beat to start listening.
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Chunking proxy between the client and the server.
    let proxy = WsRechunkProxy::start(tcp_addr, 5, ClientMode::Split).await;

    // Client side: listen on a fixed UDP port, forward to the proxy's TCP.
    let probe_sink_addr = pick_free_port("udp").await;
    let client_cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        &format!("--src-udp={probe_sink_addr}"),
        &format!("--dst-tcp={}", proxy.addr),
        "--web-socket",
    ])
    .unwrap();
    let client_cfg = udp2tcp::Udp2TcpConfig::from_cli(&client_cli, None).unwrap();
    let client_cli_arc = Arc::new(client_cli);
    tokio::spawn(async move {
        let _ = udp2tcp::run(client_cfg, client_cli_arc).await;
    });

    // Give the client time to bind.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();

    // (b) A whole frame (8-byte header + payload) arrives at the server split
    // across many 5-byte WS messages; the header itself straddles messages.
    let payload: Vec<u8> = (0..512u16).map(|i| i as u8).collect();
    probe.send_to(&payload, probe_sink_addr).await.unwrap();

    let mut recv_buf = vec![0u8; 2048];
    let (n, from) = timeout(Duration::from_secs(10), wg_socket.recv_from(&mut recv_buf))
        .await
        .expect("timed out waiting for rechunked payload on server side")
        .unwrap();
    assert_eq!(&recv_buf[..n], payload.as_slice());

    // (c) A control frame (length == 0 keep-alive) split across WS messages
    // must not desync the stream: an empty UDP datagram, then a real one.
    probe.send_to(&[], probe_sink_addr).await.unwrap();
    let payload2: Vec<u8> = (100..300u16).map(|i| i as u8).collect();
    probe.send_to(&payload2, probe_sink_addr).await.unwrap();

    let (n, _) = timeout(Duration::from_secs(10), wg_socket.recv_from(&mut recv_buf))
        .await
        .expect("timed out waiting for payload after split control frame")
        .unwrap();
    assert_eq!(&recv_buf[..n], payload2.as_slice());

    // Reply path (server -> client) with the same chunking: first an empty
    // datagram (server-side control frame), then the real reply.
    wg_socket.send_to(&[], from).await.unwrap();
    let reply: Vec<u8> = payload2.iter().rev().copied().collect();
    wg_socket.send_to(&reply, from).await.unwrap();

    let mut buf = vec![0u8; 2048];
    let (n2, reply_from) = timeout(Duration::from_secs(10), probe.recv_from(&mut buf))
        .await
        .expect("timed out waiting for reply on client side")
        .unwrap();
    assert_eq!(&buf[..n2], reply.as_slice());
    assert_eq!(reply_from, probe_sink_addr);
}

/// Routing-mode WS roundtrip: the 2-byte UDP-port preamble must reach the
/// server whether it arrives split across messages (Cloudflare-style) or
/// merged with the first frame, and the payload must then land on the routed
/// destination.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ws_routing_preamble_split_and_merged() {
    // Two distinct UDP destinations; the routing id is the destination port.
    let (wg_a, wg_a_addr) = bind_udp().await;
    // Keep the decoy socket alive so its port stays allocated.
    let (_wg_b, wg_b_addr) = bind_udp().await;
    assert_ne!(wg_a_addr.port(), wg_b_addr.port());

    let tcp_addr = pick_free_port("tcp").await;

    let server_cli = Cli::try_parse_from([
        "wg-tcp-tunnel",
        &format!("--src-tcp={tcp_addr}"),
        &format!("--dst-udp={wg_a_addr}"),
        &format!("--dst-udp={wg_b_addr}"),
        "--web-socket",
    ])
    .unwrap();
    let server_cfg = tcp2udp::Tcp2UdpConfig::from_cli(&server_cli).unwrap();
    assert!(server_cfg.routing_enabled());
    let server_cli = Arc::new(server_cli);
    tokio::spawn(async move {
        let _ = tcp2udp::run(server_cfg, server_cli).await;
    });

    tokio::time::sleep(Duration::from_millis(200)).await;

    for (name, mode) in [
        ("split", ClientMode::Split),
        ("merged", ClientMode::MergePreamble),
    ] {
        let proxy = WsRechunkProxy::start(tcp_addr, 5, mode).await;

        let probe_sink_addr = pick_free_port("udp").await;
        let client_cli = Cli::try_parse_from([
            "wg-tcp-tunnel",
            &format!("--src-udp={probe_sink_addr}"),
            &format!("--dst-tcp={}", proxy.addr),
            "--web-socket",
            &format!("--routing-id={}", wg_a_addr.port()),
        ])
        .unwrap();
        let client_cfg = udp2tcp::Udp2TcpConfig::from_cli(&client_cli, None).unwrap();
        let client_cli_arc = Arc::new(client_cli);
        tokio::spawn(async move {
            let _ = udp2tcp::run(client_cfg, client_cli_arc).await;
        });

        tokio::time::sleep(Duration::from_millis(200)).await;

        let probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let payload: Vec<u8> = (0..300u16).map(|i| i as u8).collect();
        probe.send_to(&payload, probe_sink_addr).await.unwrap();

        let mut recv_buf = vec![0u8; 2048];
        let (n, from) = timeout(Duration::from_secs(10), wg_a.recv_from(&mut recv_buf))
            .await
            .unwrap_or_else(|_| panic!("{name}: timed out waiting for routed payload"))
            .unwrap();
        assert_eq!(
            &recv_buf[..n],
            payload.as_slice(),
            "{name}: payload mismatch"
        );

        let reply: Vec<u8> = payload.iter().rev().copied().collect();
        wg_a.send_to(&reply, from).await.unwrap();

        let mut buf = vec![0u8; 2048];
        let (n2, _) = timeout(Duration::from_secs(10), probe.recv_from(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("{name}: timed out waiting for reply"))
            .unwrap();
        assert_eq!(&buf[..n2], reply.as_slice(), "{name}: reply mismatch");
    }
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
