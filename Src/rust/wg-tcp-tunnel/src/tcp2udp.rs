// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Server side: TCP listener that forwards framed UDP packets onto a real
//! UDP socket.
//!
//! This mirrors the C++ `wg::tunnel::tcp2udp` class and its session
//! subclasses (`session_raw`, `session_ws`, `session_tls`, `session_wss`).
//!
//! Per-connection flow:
//!
//! 1. Accept a TCP connection and apply socket tuning.
//! 2. (Optional) run the transport handshake (TLS, WS, or both).
//! 3. (Routing mode) read the 2-byte big-endian UDP port and look it up in
//!    the static routing map.
//! 4. Connect a UDP socket to the selected destination; this preserves the
//!    C++ behaviour where each TCP session has its own UDP socket and thus
//!    its own ephemeral source port.
//! 5. Run two concurrent loops:
//!    - `tcp -> udp`: read a framed packet, forward its payload to UDP.
//!    - `udp -> tcp`: read a UDP datagram, frame it with the peer's
//!      ports, and send it back through the transport.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use futures_util::{SinkExt, Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Mutex;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::WebSocketStream;
use tracing::{debug, error, info, trace, warn};

use crate::cli::Cli;
use crate::frame::{self, routing_id_from_bytes, Header, HEADER_LEN};
use crate::socket::{optimize_tcp_stream, optimize_udp_socket};
use crate::tls::{self, TlsServerBundle};
use crate::transport::Transport;
use crate::ws;

/// Static configuration shared by every session.
#[derive(Clone, Debug)]
pub struct Tcp2UdpConfig {
    pub src_tcp: SocketAddr,
    pub routing_map: Arc<HashMap<u16, SocketAddr>>,
    /// Single destination used when `routing_map.len() <= 1`.
    pub dst_udp_single: Option<SocketAddr>,
    pub transport: Transport,
    pub tcp_keep_alive: Option<u32>,
}

impl Tcp2UdpConfig {
    pub fn from_cli(cli: &Cli) -> io::Result<Self> {
        let src_tcp = cli
            .src_tcp
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--src-tcp required"))?;
        let mut routing_map: HashMap<u16, SocketAddr> = HashMap::new();
        for ep in &cli.dst_udp {
            if routing_map.insert(ep.port(), *ep).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("duplicate UDP destination port: {}", ep.port()),
                ));
            }
        }
        let dst_udp_single = cli.dst_udp.first().copied();
        Ok(Self {
            src_tcp,
            routing_map: Arc::new(routing_map),
            dst_udp_single,
            transport: Transport::from_cli(cli),
            tcp_keep_alive: cli.tcp_keep_alive,
        })
    }

    pub fn routing_enabled(&self) -> bool {
        self.routing_map.len() > 1
    }
}

/// Run the tcp2udp server until `shutdown` fires (or forever if it never
/// does). The function drives the accept loop; each connection runs in its
/// own spawned task.
pub async fn run(cfg: Tcp2UdpConfig, cli: Arc<Cli>) -> io::Result<()> {
    let listener = TcpListener::bind(cfg.src_tcp).await?;
    info!(
        addr = %cfg.src_tcp,
        transport = %cfg.transport,
        routing = cfg.routing_enabled(),
        "tcp2udp listening"
    );
    if cfg.routing_enabled() {
        for (port, ep) in cfg.routing_map.iter() {
            info!(route_port = port, route_udp = %ep, "tcp2udp route");
        }
    } else if let Some(ep) = cfg.dst_udp_single {
        info!(dst_udp = %ep, "tcp2udp destination");
    }

    let tls_server: Option<Arc<TlsServerBundle>> = if cfg.transport.uses_tls() {
        Some(Arc::new(tls::build_server(&cli)?))
    } else {
        None
    };

    loop {
        let (socket, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                error!("accept error: {e}");
                continue;
            }
        };
        optimize_tcp_stream(&socket, cfg.tcp_keep_alive);
        debug!(peer = %peer, "accepted connection");

        let cfg_clone = cfg.clone();
        let tls_server = tls_server.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(socket, peer, cfg_clone, tls_server).await {
                if is_disconnect(&e) {
                    debug!(peer = %peer, "session closed: {e}");
                } else {
                    warn!(peer = %peer, "session error: {e}");
                }
            }
        });
    }
}

async fn handle_connection(
    socket: TcpStream,
    peer: SocketAddr,
    cfg: Tcp2UdpConfig,
    tls_server: Option<Arc<TlsServerBundle>>,
) -> io::Result<()> {
    match cfg.transport {
        Transport::Raw => run_bytes_session(socket, peer, &cfg).await,
        Transport::Tls => {
            let acceptor = tls_server
                .as_ref()
                .ok_or_else(|| io::Error::other("TLS bundle missing"))?
                .acceptor
                .clone();
            let tls = acceptor
                .accept(socket)
                .await
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("tls: {e}")))?;
            run_bytes_session(tls, peer, &cfg).await
        }
        Transport::WebSocket => {
            let ws = ws::accept(socket).await?;
            run_ws_session(ws, peer, &cfg).await
        }
        Transport::Wss => {
            let acceptor = tls_server
                .as_ref()
                .ok_or_else(|| io::Error::other("TLS bundle missing"))?
                .acceptor
                .clone();
            let tls = acceptor
                .accept(socket)
                .await
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("tls: {e}")))?;
            let ws = ws::accept(tls).await?;
            run_ws_session(ws, peer, &cfg).await
        }
    }
}

/// Pick the UDP destination for a fresh session. For routing-enabled servers
/// this consumes the 2-byte preamble from the stream before returning.
async fn resolve_destination<S>(stream: &mut S, cfg: &Tcp2UdpConfig) -> io::Result<SocketAddr>
where
    S: AsyncRead + Unpin,
{
    if !cfg.routing_enabled() {
        return cfg
            .dst_udp_single
            .ok_or_else(|| io::Error::other("no UDP destination configured"));
    }
    let mut buf = [0u8; 2];
    stream.read_exact(&mut buf).await?;
    let port = routing_id_from_bytes(buf);
    cfg.routing_map.get(&port).copied().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unknown routing UDP port {port}"),
        )
    })
}

/// Extract the routing preamble from the incoming WebSocket byte stream. The
/// C++ `session_ws::do_read_routing_id_handler` reads it from the first
/// incoming WebSocket binary frame; we are more tolerant because a proxy edge
/// may split or merge messages, so we accumulate bytes in the shared
/// [`frame::FrameDecoder`] until the 2-byte preamble is available, then
/// consume exactly those 2 bytes and leave any trailing frame bytes (from a
/// merged message) in the decoder.
async fn resolve_destination_ws<St>(
    ws_stream: &mut St,
    decoder: &mut frame::FrameDecoder,
    cfg: &Tcp2UdpConfig,
) -> io::Result<SocketAddr>
where
    St: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    if !cfg.routing_enabled() {
        return cfg
            .dst_udp_single
            .ok_or_else(|| io::Error::other("no UDP destination configured"));
    }
    while decoder.buffered() < 2 {
        let msg = ws_stream
            .next()
            .await
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "ws closed before routing id")
            })?
            .map_err(|e| io::Error::other(format!("ws recv: {e}")))?;
        let data = match ws::message_into_binary(msg)? {
            Some(b) => b,
            None => continue, // ping/pong
        };
        decoder.push(&data)?;
    }
    let port = decoder
        .take_routing_id()
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "ws routing id truncated"))?;
    cfg.routing_map.get(&port).copied().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unknown routing UDP port {port}"),
        )
    })
}

fn udp_bind_address_for(dest: &SocketAddr) -> SocketAddr {
    match dest.ip() {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    }
}

/// Byte-stream (raw/TLS) session runner. Splits the stream into read/write
/// halves so the two forwarding loops can run concurrently.
async fn run_bytes_session<S>(
    mut stream: S,
    peer: SocketAddr,
    cfg: &Tcp2UdpConfig,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let dst = resolve_destination(&mut stream, cfg).await?;
    let udp = UdpSocket::bind(udp_bind_address_for(&dst)).await?;
    udp.connect(dst).await?;
    let _ = optimize_udp_socket(&udp);

    info!(peer = %peer, dst_udp = %dst, "tcp2udp session started");

    let (mut reader, mut writer) = tokio::io::split(stream);

    let udp = Arc::new(udp);
    let udp_writer = udp.clone();
    let udp_reader = udp.clone();

    // tcp -> udp
    let t2u = async move {
        loop {
            let mut hdr_buf = [0u8; HEADER_LEN];
            reader.read_exact(&mut hdr_buf).await?;
            let hdr = Header::from_bytes(&hdr_buf);
            if !hdr.is_valid() {
                warn!(peer = %peer, "invalid header CRC; resync by dropping byte");
                // Mirror the C++ behaviour which also just skips forward one
                // header-read. The underlying TCP connection is either
                // corrupt (and will keep failing) or the next frame is
                // realigned at a header boundary.
                continue;
            }
            if hdr.is_control() {
                trace!(peer = %peer, "control packet");
                continue;
            }
            let mut body = vec![0u8; hdr.length as usize];
            reader.read_exact(&mut body).await?;
            trace!(peer = %peer, len = body.len(), "tcp->udp");
            if let Err(e) = udp_writer.send(&body).await {
                warn!(peer = %peer, "udp send: {e}");
            }
        }
        #[allow(unreachable_code)]
        Ok::<(), io::Error>(())
    };

    // udp -> tcp
    let u2t = async move {
        let mut buf = vec![0u8; 65536];
        loop {
            let n = udp_reader.recv(&mut buf).await?;
            trace!(peer = %peer, len = n, "udp->tcp");
            frame::write_frame(&mut writer, peer.port(), dst.port(), &buf[..n]).await?;
        }
        #[allow(unreachable_code)]
        Ok::<(), io::Error>(())
    };

    tokio::select! {
        r = t2u => r?,
        r = u2t => r?,
    }
    Ok(())
}

async fn run_ws_session<S>(
    ws: WebSocketStream<S>,
    peer: SocketAddr,
    cfg: &Tcp2UdpConfig,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // Split before resolving the destination: the routing preamble arrives
    // over the WebSocket byte stream.
    let (mut ws_sink, mut ws_stream) = ws.split();

    // Shared byte-stream decoder: consumed first by the routing-preamble
    // handler, then by the ws -> udp loop below. Any bytes past the 2-byte
    // preamble in the first message (edge-merged) stay buffered for the loop.
    let mut decoder = frame::FrameDecoder::new();
    let dst = resolve_destination_ws(&mut ws_stream, &mut decoder, cfg).await?;

    let udp = UdpSocket::bind(udp_bind_address_for(&dst)).await?;
    udp.connect(dst).await?;
    let _ = optimize_udp_socket(&udp);

    info!(peer = %peer, dst_udp = %dst, "tcp2udp WS session started");

    let udp = Arc::new(udp);
    let udp_w = udp.clone();
    let udp_r = udp.clone();

    // ws -> udp
    let ws_to_udp = async move {
        // The WebSocket messages are a byte STREAM, not one frame per
        // message: a proxy edge (e.g. Cloudflare tcp:// ingress) re-chunks
        // the origin's writes into arbitrary-size binary messages, so a
        // frame may arrive split across messages (or several may arrive
        // merged). Buffer and decode as many complete frames as possible.
        // Drain first: the routing-preamble handler may have left whole
        // frames in the decoder (preamble merged with the first frame).
        while let Some(dg) = decoder.try_next() {
            forward_datagram(dg, &udp_w, peer).await;
        }
        while let Some(msg) = ws_stream.next().await {
            let msg = msg.map_err(|e| io::Error::other(format!("ws recv: {e}")))?;
            let data = match ws::message_into_binary(msg)? {
                Some(b) => b,
                None => continue,
            };
            if let Err(e) = decoder.push(&data) {
                warn!(peer = %peer, "ws frame buffer overflow: {e}");
                continue;
            }
            while let Some(dg) = decoder.try_next() {
                forward_datagram(dg, &udp_w, peer).await;
            }
            let dropped = decoder.take_dropped();
            if dropped > 0 {
                warn!(peer = %peer, dropped, "ws stream resync: discarded misaligned bytes");
            }
        }
        Ok::<(), io::Error>(())
    };

    // udp -> ws
    let udp_to_ws = async move {
        let mut buf = vec![0u8; 65536];
        loop {
            let n = udp_r.recv(&mut buf).await?;
            trace!(peer = %peer, len = n, "udp->ws");
            let framed = frame::encode_frame(peer.port(), dst.port(), &buf[..n])?;
            ws_sink
                .send(Message::binary(framed))
                .await
                .map_err(|e| io::Error::other(format!("ws send: {e}")))?;
        }
        #[allow(unreachable_code)]
        Ok::<(), io::Error>(())
    };

    tokio::select! {
        r = ws_to_udp => r?,
        r = udp_to_ws => r?,
    }
    Ok(())
}

/// Forward one reassembled WS datagram to the connected UDP destination.
/// Control (keep-alive) frames are consumed and dropped.
async fn forward_datagram(dg: frame::Datagram, udp: &UdpSocket, peer: SocketAddr) {
    if dg.is_control() {
        trace!(peer = %peer, "ws control");
        return;
    }
    trace!(peer = %peer, len = dg.payload.len(), "ws->udp");
    if let Err(e) = udp.send(&dg.payload).await {
        warn!(peer = %peer, "udp send: {e}");
    }
}

/// Keep a per-process guard so that repeated TLS binds don't leak state; used
/// only in tests today but useful if we ever add hot-reload.
#[allow(dead_code)]
static TLS_ONCE: Mutex<()> = Mutex::const_new(());

/// Heuristic for "peer disconnected cleanly" errors so we can log them at
/// debug instead of warn.
fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

// TlsStream type-alias re-export so external modules can refer to the
// concrete TLS server-side stream used here without pulling in tokio_rustls
// themselves.
pub type ServerTlsStream = TlsStream<TcpStream>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn cli_from(args: &[&str]) -> Cli {
        let mut full = vec!["wg-tcp-tunnel"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).unwrap()
    }

    #[test]
    fn config_detects_routing_mode() {
        let cli = cli_from(&[
            "--src-tcp=0.0.0.0:0",
            "--dst-udp=127.0.0.1:51820",
            "--dst-udp=127.0.0.1:51821",
        ]);
        let cfg = Tcp2UdpConfig::from_cli(&cli).unwrap();
        assert!(cfg.routing_enabled());
        assert_eq!(cfg.routing_map.len(), 2);
    }

    #[test]
    fn config_single_destination() {
        let cli = cli_from(&["--src-tcp=0.0.0.0:0", "--dst-udp=127.0.0.1:51820"]);
        let cfg = Tcp2UdpConfig::from_cli(&cli).unwrap();
        assert!(!cfg.routing_enabled());
        assert_eq!(cfg.dst_udp_single.unwrap().port(), 51820);
    }

    #[test]
    fn config_rejects_duplicate_udp_port() {
        let cli = cli_from(&[
            "--src-tcp=0.0.0.0:0",
            "--dst-udp=127.0.0.1:51820",
            "--dst-udp=127.0.0.2:51820",
        ]);
        Tcp2UdpConfig::from_cli(&cli).unwrap_err();
    }
}
