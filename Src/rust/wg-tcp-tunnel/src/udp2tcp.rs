//! Client side: UDP listener that forwards packets to a TCP tunnel, with a
//! per-source connection pool so each WireGuard peer gets its own TCP
//! session (and therefore its own return path on the server side).
//!
//! Mirrors `wg::tunnel::udp2tcp` from the C++ implementation, including:
//!
//! - One UDP socket shared by all sources, `recv_from` in a loop.
//! - Per-source `SourceConnection`: owns its TCP stream and a bounded
//!   queue of outbound `QueuedPacket`s.
//! - Periodic cleanup of idle sources (120 s threshold).
//! - Optional warmup: send 3 dummy datagrams at startup to encourage the
//!   server to establish TCP state before the first real WireGuard packet.
//! - Optional routing-ID preamble: 2-byte big-endian port sent before the
//!   first framed datagram.
//! - TLS / WebSocket / WSS transports layered over the TCP connection.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, trace, warn};

use crate::cli::{
    Cli, TcpEndpoint, CONNECTION_IDLE_TIMEOUT_SECS, DEFAULT_MAX_CONNECTIONS, DEFAULT_MAX_QUEUE_SIZE,
};
use crate::frame::{self, routing_id_bytes, Header, HEADER_LEN};
use crate::socket::{optimize_tcp_socket, optimize_tcp_stream, optimize_udp_socket};
use crate::tls::{self, TlsClientBundle};
use crate::transport::Transport;
use crate::ws;

/// One UDP datagram queued for TCP transmission. We preserve the source so
/// the TCP reader can route the reply back to the right WireGuard peer.
#[derive(Clone, Debug)]
pub struct QueuedPacket {
    pub source: SocketAddr,
    pub data: Bytes,
}

/// Outbound frame coalescing caps. Only packets *already queued* behind the
/// one we blocked on are batched, so no artificial latency is added: the
/// batch is exactly what piled up while the previous write was in flight.
const MAX_BATCH_FRAMES: usize = 48;
/// Well under any WebSocket message limit (server accepts <= 128 KiB) and
/// small enough that a single TLS record / TCP segment burst stays snappy.
const MAX_BATCH_BYTES: usize = 32 * 1024;

/// Drain packets that are immediately available from `rx`, appending each as
/// a frame to `batch`. Stops at the batch caps or when the queue is empty.
/// The caller must have appended at least one frame already (the one its
/// blocking `recv` returned).
fn drain_queued(
    rx: &mut mpsc::Receiver<QueuedPacket>,
    batch: &mut BytesMut,
    dst_port: u16,
) -> io::Result<()> {
    let mut frames = 1;
    while frames < MAX_BATCH_FRAMES && batch.len() < MAX_BATCH_BYTES {
        match rx.try_recv() {
            Ok(next) => {
                trace!(source = %next.source, len = next.data.len(), "udp->tcp");
                frame::append_frame(batch, next.source.port(), dst_port, &next.data)?;
                frames += 1;
            }
            Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected) => {
                break;
            }
        }
    }
    Ok(())
}

/// Static configuration derived from the CLI + environment.
#[derive(Clone, Debug)]
pub struct Udp2TcpConfig {
    pub src_udp: SocketAddr,
    pub dst_host: String,
    pub dst_port: u16,
    pub dst_hostname: Option<String>,
    pub transport: Transport,
    pub tcp_keep_alive: Option<u32>,
    pub max_connections: usize,
    pub max_queue_size: usize,
    pub routing_id: Option<u16>,
    pub warmup: bool,
    pub ws_headers: Vec<String>,
    pub ws_uri: http::Uri,
    /// Optional hook invoked with the raw fd of every outbound TCP socket
    /// right after creation and before connect. Hosts use this to exempt the
    /// tunnel's sockets from VPN routing (Android `VpnService.protect`).
    pub socket_protector: SocketProtector,

    // Timeout / keep-alive knobs. `None` disables the operation's timeout,
    // matching the CLI's historical behaviour; the C ABI (`capi`) sets these
    // from the peer configuration keys.
    pub connect_timeout: Option<Duration>,
    pub read_timeout: Option<Duration>,
    pub write_timeout: Option<Duration>,
    pub handshake_timeout: Option<Duration>,
    /// Application-level keep-alive: interval at which a zero-length control
    /// frame is written on every active connection to keep edge/NAT state
    /// alive. `None` disables.
    pub app_keep_alive: Option<Duration>,
}

/// Optional socket-protection hook shared with the forwarding loop.
///
/// The closure receives the raw file descriptor of a freshly created outbound
/// TCP socket before it connects; it must return `true` when the socket may
/// be used. Failures are logged but never fatal: a socket that could not be
/// protected still dials (the host decides the consequences).
#[derive(Clone, Default)]
pub struct SocketProtector(pub Option<Arc<dyn Fn(i32) -> bool + Send + Sync>>);

impl std::fmt::Debug for SocketProtector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocketProtector").finish_non_exhaustive()
    }
}

impl Udp2TcpConfig {
    pub fn from_cli(cli: &Cli, dst_hostname: Option<String>) -> io::Result<Self> {
        let src_udp = cli
            .src_udp
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--src-udp required"))?;
        let dst_tcp = cli
            .dst_tcp
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--dst-tcp required"))?;

        let transport = Transport::from_cli(cli);
        let max_connections = cli
            .max_connections
            .unwrap_or(DEFAULT_MAX_CONNECTIONS)
            .max(1);
        let max_queue_size = std::env::var("MAX_QUEUE_SIZE")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_MAX_QUEUE_SIZE);
        let warmup = std::env::var("ENABLE_WARMUP")
            .ok()
            .map(|s| crate::cli::env_truthy(&s))
            .unwrap_or(false);

        // Prefer the literal host as typed on the command line (recovered from
        // argv) so TLS SNI / the WebSocket Host header survive DNS resolution.
        let hostname = dst_hostname.or_else(|| Some(dst_tcp.host.clone()));
        let ws_uri = build_ws_uri(cli, hostname.as_deref(), dst_tcp.port)?;

        Ok(Self {
            src_udp,
            dst_host: dst_tcp.host,
            dst_port: dst_tcp.port,
            dst_hostname: hostname,
            transport,
            tcp_keep_alive: cli.tcp_keep_alive,
            max_connections,
            max_queue_size,
            routing_id: cli.routing_id,
            warmup,
            ws_headers: cli.web_socket_header.clone(),
            ws_uri,
            socket_protector: SocketProtector::default(),
            connect_timeout: None,
            read_timeout: None,
            write_timeout: None,
            handshake_timeout: None,
            app_keep_alive: None,
        })
    }
}

fn build_ws_uri(cli: &Cli, hostname: Option<&str>, port: u16) -> io::Result<http::Uri> {
    let scheme = if cli.tls { "wss" } else { "ws" };
    let authority = match hostname {
        Some(h) => format!("{}:{}", h, port),
        None => format!("{port}"),
    };
    format!("{scheme}://{authority}/")
        .parse()
        .map_err(|e: http::uri::InvalidUri| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("bad WS URI: {e}"))
        })
}

/// Bind the client's UDP listener and return the socket, so callers can
/// learn the assigned local port before the forwarding loop starts.
///
/// The socket is returned wrapped in `Arc` because the forwarding loop and
/// every per-source connection share it.
pub async fn bind_udp(cfg: &Udp2TcpConfig) -> io::Result<Arc<UdpSocket>> {
    let udp = Arc::new(UdpSocket::bind(cfg.src_udp).await?);
    let _ = optimize_udp_socket(&udp);
    info!(
        listen = %cfg.src_udp,
        target = %cfg.dst_host,
        transport = %cfg.transport,
        max_conn = cfg.max_connections,
        "udp2tcp started"
    );
    Ok(udp)
}

/// Build the client TLS bundle for `cfg`, or `None` when the transport does
/// not use TLS. Split out of the loop so library consumers (the C ABI) can
/// substitute a bundle built from in-memory parameters.
pub fn build_tls_bundle(
    cfg: &Udp2TcpConfig,
    cli: &Cli,
) -> io::Result<Option<Arc<TlsClientBundle>>> {
    if cfg.transport.uses_tls() {
        Ok(Some(Arc::new(tls::build_client(
            cli,
            cfg.dst_hostname.as_deref(),
        )?)))
    } else {
        Ok(None)
    }
}

/// Run the udp2tcp client forever, owning the UDP socket and a per-source
/// connection map. Compatible entry point for the CLI: binds on `cfg.src_udp`
/// and runs until the process exits.
pub async fn run(cfg: Udp2TcpConfig, cli: Arc<Cli>) -> io::Result<()> {
    let udp = bind_udp(&cfg).await?;
    let tls_bundle = build_tls_bundle(&cfg, &cli)?;
    let shutdown = CancellationToken::new();
    let (_reconnect_tx, reconnect_rx) = mpsc::unbounded_channel();
    run_loop(udp, cfg, tls_bundle, shutdown, reconnect_rx).await
}

/// Run the forwarding loop until `shutdown` fires. `udp` must be the socket
/// returned by [`bind_udp`].
///
/// A `reconnect_rx` signal tears down every per-source TCP session; the UDP
/// socket (and therefore the local port) stays bound, and the next packet
/// from each source transparently re-dials.
pub async fn run_loop(
    udp: Arc<UdpSocket>,
    cfg: Udp2TcpConfig,
    tls_bundle: Option<Arc<TlsClientBundle>>,
    shutdown: CancellationToken,
    mut reconnect_rx: mpsc::UnboundedReceiver<()>,
) -> io::Result<()> {
    let conns: Arc<Mutex<HashMap<SocketAddr, ConnHandle>>> = Arc::new(Mutex::new(HashMap::new()));
    let semaphore = Arc::new(Semaphore::new(cfg.max_connections));

    // Idle-cleanup task.
    {
        let conns = conns.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(cleanup_task(conns, shutdown));
    }

    // Optional warmup.
    if cfg.warmup {
        let src = cfg.src_udp;
        let host = cfg.dst_host.clone();
        let port = cfg.dst_port;
        tokio::spawn(async move {
            if let Err(e) = warmup_task(src, &host, port).await {
                debug!("warmup: {e}");
            }
        });
    }

    let mut buf = vec![0u8; 65536];
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                debug!("udp2tcp shutdown requested");
                return Ok(());
            }
            _ = reconnect_rx.recv() => {
                // Reconnect request (e.g. network change): drop every live
                // per-source session. The local UDP socket stays bound; the
                // next datagram from each source opens a fresh TCP session.
                let mut map = conns.lock().await;
                let n = map.len();
                map.clear();
                debug!(connections = n, "reconnect requested: dropped all source connections");
            }
            r = udp.recv_from(&mut buf) => {
                let (n, source) = match r {
                    Ok(v) => v,
                    Err(e) => {
                        warn!("udp recv_from: {e}");
                        continue;
                    }
                };
                let data = Bytes::copy_from_slice(&buf[..n]);
                let packet = QueuedPacket { source, data };
                trace!(source = %source, len = n, "udp ingress");

                // Fast path: existing connection.
                {
                    let mut map = conns.lock().await;
                    let action = if let Some(handle) = map.get(&source) {
                        if handle.sender.is_closed() {
                            Some(false) // remove
                        } else {
                            match handle.sender.try_send(packet.clone()) {
                                Ok(_) => {
                                    handle.touch();
                                    Some(true) // continue
                                }
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    warn!(source = %source, "send queue full, dropping packet");
                                    handle.touch();
                                    Some(true) // continue anyway
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                    Some(false) // remove
                                }
                            }
                        }
                    } else {
                        None // no existing connection
                    };
                    match action {
                        Some(true) => continue,
                        Some(false) => {
                            map.remove(&source);
                        }
                        None => {}
                    }
                }

                // Slow path: new connection (if we have slot budget).
                let permit = match semaphore.clone().try_acquire_owned() {
                    Ok(p) => p,
                    Err(_) => {
                        warn!(source = %source, "max_connections reached, dropping packet");
                        continue;
                    }
                };
                let (tx, rx) = mpsc::channel::<QueuedPacket>(cfg.max_queue_size);
                // Seed the queue with the packet that opened this connection.
                if tx.try_send(packet).is_err() {
                    continue;
                }
                let handle = ConnHandle::new(tx);
                let activity = handle.last_activity.clone();
                conns.lock().await.insert(source, handle);

                let cfg_c = cfg.clone();
                let udp_c = udp.clone();
                let conns_c = conns.clone();
                let tls_c = tls_bundle.clone();
                let shutdown_c = shutdown.clone();
                tokio::spawn(async move {
                    let _permit = permit; // held for the life of the connection
                    if let Err(e) = run_source_connection(source, rx, udp_c, cfg_c, tls_c, activity, shutdown_c).await {
                        if !is_disconnect(&e) {
                            warn!(source = %source, "connection error: {e}");
                        } else {
                            debug!(source = %source, "connection closed: {e}");
                        }
                    }
                    conns_c.lock().await.remove(&source);
                });
            }
        }
    }
}

/// Handle tracking a single per-source TCP session.
struct ConnHandle {
    sender: mpsc::Sender<QueuedPacket>,
    last_activity: Arc<std::sync::Mutex<Instant>>,
}

impl ConnHandle {
    fn new(sender: mpsc::Sender<QueuedPacket>) -> Self {
        Self {
            sender,
            last_activity: Arc::new(std::sync::Mutex::new(Instant::now())),
        }
    }

    fn touch(&self) {
        // Recover from a poisoned lock instead of panicking: the guarded value
        // is a plain Instant whose critical sections cannot panic, and this is
        // a long-running tunnel built with panic="abort" where one poisoned
        // mutex must not abort the whole process.
        *self.last_activity.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }
}

async fn cleanup_task(
    conns: Arc<Mutex<HashMap<SocketAddr, ConnHandle>>>,
    shutdown: CancellationToken,
) {
    let mut ticker = tokio::time::interval(Duration::from_secs(30));
    let threshold = Duration::from_secs(CONNECTION_IDLE_TIMEOUT_SECS);
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            _ = shutdown.cancelled() => return,
        }
        let now = Instant::now();
        let mut map = conns.lock().await;
        map.retain(|src, handle| {
            let last = *handle
                .last_activity
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let idle = now.saturating_duration_since(last);
            let alive = idle < threshold && !handle.sender.is_closed();
            if !alive {
                debug!(source = %src, idle_secs = idle.as_secs(), "cleaning idle connection");
            }
            alive
        });
    }
}

async fn warmup_task(src_udp: SocketAddr, dst_host: &str, dst_port: u16) -> io::Result<()> {
    // Match the C++ warmup: 3 dummy packets at 200 ms intervals then rest.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut addrs = TcpEndpoint {
        host: dst_host.to_string(),
        port: dst_port,
    }
    .resolve()
    .await?;
    let bind = udp_bind_address_for(&addrs.remove(0));
    for i in 1..=3 {
        match UdpSocket::bind(bind).await {
            Ok(s) => {
                if s.connect(src_udp).await.is_ok() {
                    let _ = s.send(&[0u8; 16]).await;
                    debug!(packet = i, "warmup datagram sent");
                }
            }
            Err(e) => debug!("warmup: bind failed: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

fn udp_bind_address_for(dest: &SocketAddr) -> SocketAddr {
    match dest.ip() {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    }
}

/// Open a fresh TCP socket to the server, honour the socket-tuning knobs, and
/// return the connected stream. DNS hostnames are resolved per connection so
/// failover across resolved addresses works without reconfiguring.
async fn connect_tcp(cfg: &Udp2TcpConfig) -> io::Result<TcpStream> {
    let endpoint = TcpEndpoint {
        host: cfg.dst_host.clone(),
        port: cfg.dst_port,
    };
    let addrs = timeout_if(cfg.connect_timeout, endpoint.resolve()).await?;
    let mut last_err: Option<io::Error> = None;
    for addr in addrs {
        let socket = match addr.ip() {
            IpAddr::V4(_) => TcpSocket::new_v4()?,
            IpAddr::V6(_) => TcpSocket::new_v6()?,
        };
        if let Some(protect) = cfg.socket_protector.0.as_ref() {
            if !protect(socket.as_raw_fd()) {
                warn!("socket protector rejected fd {}", socket.as_raw_fd());
            }
        }
        optimize_tcp_socket(&socket, cfg.tcp_keep_alive);
        match timeout_if(cfg.connect_timeout, socket.connect(addr)).await {
            Ok(stream) => {
                optimize_tcp_stream(&stream, cfg.tcp_keep_alive);
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("no addresses to connect to")))
}

/// Wrap a fallible future in an optional timeout. `None` runs it untouched.
async fn timeout_if<T>(
    timeout: Option<Duration>,
    fut: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    match timeout {
        Some(d) => match tokio::time::timeout(d, fut).await {
            Ok(r) => r,
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("operation timed out after {d:?}"),
            )),
        },
        None => fut.await,
    }
}

async fn run_source_connection(
    source: SocketAddr,
    mut rx: mpsc::Receiver<QueuedPacket>,
    udp: Arc<UdpSocket>,
    cfg: Udp2TcpConfig,
    tls_bundle: Option<Arc<TlsClientBundle>>,
    activity: Arc<std::sync::Mutex<Instant>>,
    shutdown: CancellationToken,
) -> io::Result<()> {
    let stream = connect_tcp(&cfg).await?;
    info!(source = %source, dst = %cfg.dst_host, "tcp dial ok");

    match cfg.transport {
        Transport::Raw => run_bytes_conn(stream, source, &cfg, &udp, &mut rx, &activity, &shutdown).await,
        Transport::Tls => {
            let bundle = tls_bundle.ok_or_else(|| io::Error::other("missing TLS bundle"))?;
            let tls = timeout_if(
                cfg.handshake_timeout,
                bundle
                    .connector
                    .connect(bundle.server_name.clone(), stream),
            )
            .await
            .map_err(|e| io::Error::other(format!("tls: {e}")))?;
            run_bytes_conn(tls, source, &cfg, &udp, &mut rx, &activity, &shutdown).await
        }
        Transport::WebSocket => {
            let ws = timeout_if(cfg.handshake_timeout, ws::connect(stream, cfg.ws_uri.clone(), &cfg.ws_headers))
                .await?;
            run_ws_conn(ws, source, &cfg, &udp, &mut rx, &activity, &shutdown).await
        }
        Transport::Wss => {
            let bundle = tls_bundle.ok_or_else(|| io::Error::other("missing TLS bundle"))?;
            let tls = timeout_if(
                cfg.handshake_timeout,
                bundle
                    .connector
                    .connect(bundle.server_name.clone(), stream),
            )
            .await
            .map_err(|e| io::Error::other(format!("tls: {e}")))?;
            let ws = timeout_if(cfg.handshake_timeout, ws::connect(tls, cfg.ws_uri.clone(), &cfg.ws_headers))
                .await?;
            run_ws_conn(ws, source, &cfg, &udp, &mut rx, &activity, &shutdown).await
        }
    }
}

async fn run_bytes_conn<S>(
    mut stream: S,
    source: SocketAddr,
    cfg: &Udp2TcpConfig,
    udp: &Arc<UdpSocket>,
    rx: &mut mpsc::Receiver<QueuedPacket>,
    activity: &Arc<std::sync::Mutex<Instant>>,
    shutdown: &CancellationToken,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // Routing preamble (server in routing mode expects 2-byte port).
    if let Some(id) = cfg.routing_id {
        timeout_if(cfg.write_timeout, stream.write_all(&routing_id_bytes(id))).await?;
    }

    let (reader, writer) = tokio::io::split(stream);

    // Application keep-alive: periodic zero-length control frame. The writer
    // is shared with the udp->tcp loop through a mutex so both can emit.
    let writer = Arc::new(Mutex::new(writer));
    if let Some(interval) = cfg.app_keep_alive {
        let writer_ka = writer.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = shutdown.cancelled() => return,
                }
                let mut w = writer_ka.lock().await;
                if frame::write_frame(&mut *w, 0, 0, &[]).await.is_err() {
                    return; // connection is gone; the main loop will notice
                }
            }
        });
    }

    let udp_for_reader = udp.clone();
    let source_for_reader = source;
    let activity_r = activity.clone();

    let tcp_to_udp = async move {
        let mut reader = reader;
        loop {
            let mut hdr_buf = [0u8; HEADER_LEN];
            timeout_if(cfg.read_timeout, tokio::io::AsyncReadExt::read_exact(&mut reader, &mut hdr_buf)).await?;
            let hdr = Header::from_bytes(&hdr_buf);
            if !hdr.is_valid() {
                warn!(source = %source_for_reader, "invalid header CRC");
                continue;
            }
            if hdr.is_control() {
                trace!(source = %source_for_reader, "control");
                continue;
            }
            let mut body = vec![0u8; hdr.length as usize];
            timeout_if(cfg.read_timeout, tokio::io::AsyncReadExt::read_exact(&mut reader, &mut body)).await?;
            trace!(source = %source_for_reader, len = body.len(), "tcp->udp(reply)");
            *activity_r.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
            if let Err(e) = udp_for_reader.send_to(&body, source_for_reader).await {
                warn!(source = %source_for_reader, "udp send_to: {e}");
            }
        }
        #[allow(unreachable_code)]
        Ok::<(), io::Error>(())
    };

    let udp_to_tcp = async move {
        // Coalesce queued frames into a single write + flush so each burst
        // produces one syscall / TLS record instead of one per datagram.
        let mut batch = BytesMut::new();
        while let Some(pkt) = rx.recv().await {
            trace!(source = %pkt.source, len = pkt.data.len(), "udp->tcp");
            batch.clear();
            frame::append_frame(&mut batch, pkt.source.port(), cfg.dst_port, &pkt.data)?;
            drain_queued(rx, &mut batch, cfg.dst_port)?;
            let mut w = writer.lock().await;
            timeout_if(
                cfg.write_timeout,
                async {
                    w.write_all(&batch).await?;
                    w.flush().await
                },
            )
            .await?;
        }
        Ok::<(), io::Error>(())
    };

    tokio::select! {
        r = tcp_to_udp => r?,
        r = udp_to_tcp => r?,
    }
    Ok(())
}

async fn run_ws_conn<S>(
    mut ws: WebSocketStream<S>,
    source: SocketAddr,
    cfg: &Udp2TcpConfig,
    udp: &Arc<UdpSocket>,
    rx: &mut mpsc::Receiver<QueuedPacket>,
    activity: &Arc<std::sync::Mutex<Instant>>,
    shutdown: &CancellationToken,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // Routing preamble: tungstenite sends binary messages, so pack the 2
    // bytes into a one-shot binary frame before the first real packet.
    if let Some(id) = cfg.routing_id {
        timeout_if(
            cfg.write_timeout,
            async {
                ws.send(Message::binary(routing_id_bytes(id).to_vec()))
                    .await
                    .map_err(|e| io::Error::other(format!("ws send: {e}")))
            },
        )
        .await?;
    }

    let (ws_sink, mut ws_stream) = ws.split();

    // Application keep-alive: periodic zero-length control frame. The sink is
    // shared with the udp->ws loop through a mutex.
    let ws_sink = Arc::new(Mutex::new(ws_sink));
    if let Some(interval) = cfg.app_keep_alive {
        let sink_ka = ws_sink.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = shutdown.cancelled() => return,
                }
                let mut s = sink_ka.lock().await;
                let framed = match frame::encode_frame(0, 0, &[]) {
                    Ok(f) => f,
                    Err(_) => return,
                };
                if s.send(Message::binary(framed)).await.is_err() {
                    return; // connection is gone
                }
            }
        });
    }

    let udp_for_reader = udp.clone();
    let source_for_reader = source;
    let activity_r = activity.clone();

    let ws_to_udp = async move {
        // The WebSocket messages are a byte STREAM, not one frame per
        // message: a proxy edge (e.g. Cloudflare tcp:// ingress) re-chunks
        // the origin's writes into arbitrary-size binary messages, so a
        // frame may arrive split across messages (or several may arrive
        // merged). Buffer and decode as many complete frames as possible.
        let mut decoder = frame::FrameDecoder::new();
        loop {
            let msg = timeout_if(
                cfg.read_timeout,
                async {
                    ws_stream
                        .next()
                        .await
                        .transpose()
                        .map_err(|e| io::Error::other(format!("ws recv: {e}")))
                },
            )
            .await?;
            let Some(msg) = msg else { break };
            let data = match ws::message_into_binary(msg)? {
                Some(b) => b,
                None => continue,
            };
            if let Err(e) = decoder.push(&data) {
                warn!(source = %source_for_reader, "ws frame buffer overflow: {e}");
                continue;
            }
            while let Some(dg) = decoder.try_next() {
                if dg.is_control() {
                    trace!(source = %source_for_reader, "ws control");
                    continue;
                }
                *activity_r.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
                if let Err(e) = udp_for_reader.send_to(&dg.payload, source_for_reader).await {
                    warn!(source = %source_for_reader, "udp send_to: {e}");
                }
            }
            let dropped = decoder.take_dropped();
            if dropped > 0 {
                warn!(source = %source_for_reader, dropped, "ws stream resync: discarded misaligned bytes");
            }
        }
        Ok::<(), io::Error>(())
    };

    let udp_to_ws = async move {
        // Multiple UDP-over-TCP frames per WebSocket message are safe: the
        // peer decodes messages as a byte stream (FrameDecoder), so batching
        // several queued datagrams into one binary message just removes
        // per-datagram frame/flush/TLS-record overhead.
        let mut batch = BytesMut::new();
        while let Some(pkt) = rx.recv().await {
            trace!(source = %pkt.source, len = pkt.data.len(), "udp->ws");
            batch.clear();
            frame::append_frame(&mut batch, pkt.source.port(), cfg.dst_port, &pkt.data)?;
            drain_queued(rx, &mut batch, cfg.dst_port)?;
            let msg = batch.to_vec();
            let mut s = ws_sink.lock().await;
            timeout_if(
                cfg.write_timeout,
                async {
                    s.send(Message::binary(msg))
                        .await
                        .map_err(|e| io::Error::other(format!("ws send: {e}")))
                },
            )
            .await?;
        }
        Ok::<(), io::Error>(())
    };

    tokio::select! {
        r = ws_to_udp => r?,
        r = udp_to_ws => r?,
    }
    Ok(())
}

fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

// Re-export for consumers that want to refer to the client TLS stream type
// without pulling tokio_rustls in directly.
pub type ClientTlsStream = TlsStream<TcpStream>;

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn cli_from(args: &[&str]) -> Cli {
        let mut full = vec!["wg-tcp-tunnel"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).unwrap()
    }

    #[test]
    fn config_defaults() {
        std::env::remove_var("MAX_QUEUE_SIZE");
        std::env::remove_var("ENABLE_WARMUP");
        let cli = cli_from(&["--src-udp=127.0.0.1:0", "--dst-tcp=127.0.0.1:51820"]);
        let cfg = Udp2TcpConfig::from_cli(&cli, None).unwrap();
        assert_eq!(cfg.max_connections, DEFAULT_MAX_CONNECTIONS);
        assert_eq!(cfg.max_queue_size, DEFAULT_MAX_QUEUE_SIZE);
        assert!(!cfg.warmup);
        assert_eq!(cfg.transport, Transport::Raw);
        assert_eq!(cfg.ws_uri.scheme_str(), Some("ws"));
    }

    #[test]
    fn config_wss_uri_uses_hostname() {
        let cli = cli_from(&[
            "--src-udp=127.0.0.1:0",
            "--dst-tcp=127.0.0.1:443",
            "--tls",
            "--web-socket",
        ]);
        let cfg = Udp2TcpConfig::from_cli(&cli, Some("vpn.example.com".to_string())).unwrap();
        assert_eq!(cfg.ws_uri.scheme_str(), Some("wss"));
        assert_eq!(cfg.ws_uri.host(), Some("vpn.example.com"));
        assert_eq!(cfg.ws_uri.port_u16(), Some(443));
    }
}
