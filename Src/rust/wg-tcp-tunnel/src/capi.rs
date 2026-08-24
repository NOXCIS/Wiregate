//! C ABI for embedding the wg-tcp-tunnel client in a host application
//! (currently the Apple Network Extension).
//!
//! Implements every symbol declared in `wiregate-apple/Sources/WireGuardKitCpp/wgtcptunnel.h`:
//!
//! - `wgtcptunnelStart` / `wgtcptunnelStartWithTimeouts` / `wgtcptunnelStartWithTls`
//! - `wgtcptunnelStop`, `wgtcptunnelGetLocalPort`, `wgtcptunnelReconnect`
//! - `wgtcptunnelSetSocketProtector`
//! - `wgtcptunnelSetLogger`, `wgtcptunnelSetLogFile`
//! - `wgtcptunnelGetLastError`, `wgtcptunnelVersion`
//!
//! Design notes:
//!
//! - Each started client runs a **current-thread tokio runtime on its own OS
//!   thread**, so the caller's runloop / dispatch queue never blocks and the
//!   Network Extension's constraints on threads are satisfied.
//! - The local UDP socket stays bound for the lifetime of the handle;
//!   `wgtcptunnelReconnect` tears down every per-source TCP session (the next
//!   datagram re-dials) without changing the local port, matching the C++
//!   client's reconnect semantics.
//! - No custom WebSocket headers are supported or sent (Cloudflare Access is
//!   out of scope for the Apple client; auth is WireGuard/AmneziaWG only).
//! - Error strings and the version string are returned as `malloc`-allocated
//!   buffers so the caller's `free()` is the matching deallocator.
//! - The health-check interval, max queue age, and max reconnect delay knobs
//!   are parsed but intentionally not wired up: the Rust client re-dials
//!   per-source connections on demand (queue drop + read timeouts cover the
//!   stall cases those knobs exist for), and the C++ values are accepted so
//!   configs never fail to start.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::field::{self, Visit};
use tracing::{span, Event, Id, Level, Metadata, Subscriber};

use crate::cli::{TcpEndpoint, DEFAULT_MAX_CONNECTIONS, DEFAULT_MAX_QUEUE_SIZE};
use crate::tls::{build_client_with_params, ClientTlsParams};
use crate::transport::Transport;
use crate::udp2tcp::{self, SocketProtector, Udp2TcpConfig};

// ---------------------------------------------------------------------------
// C struct layouts (must match wgtcptunnel.h byte-for-byte)
// ---------------------------------------------------------------------------

/// Timeout configuration structure for wg-tcp-tunnel.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct WgTcpTunnelTimeoutConfig {
    pub connect_timeout: c_int,      // Connection timeout in seconds (default: 10)
    pub read_timeout: c_int,         // Read operation timeout in seconds (default: 30)
    pub write_timeout: c_int,        // Write operation timeout in seconds (default: 30)
    pub handshake_timeout: c_int,    // WebSocket handshake timeout in seconds (default: 10)
    pub health_check_interval: c_int, // Health check interval in seconds (default: 60)
    pub max_queue_age: c_int,        // Max queue age in seconds (default: 5)
    pub max_reconnect_delay: c_int,  // Max reconnect delay in seconds (default: 60)
}

/// TLS configuration structure for wg-tcp-tunnel.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct WgTcpTunnelTlsConfig {
    pub use_tls: c_int,              // Whether to use TLS (1 = yes, 0 = no)
    pub ca_certificate: *const c_char, // CA certificate in PEM format (NULL for system default)
    pub allow_self_signed: c_int,    // Allow self-signed certificates (1 = yes, 0 = no)
    pub skip_verification: c_int,    // Skip certificate verification (1 = yes, 0 = no) - INSECURE
}

/// Logger callback type: (context, log level, message). Level 0 = info,
/// 1 = error/critical.
pub type WgTcpTunnelLoggerFn = unsafe extern "C" fn(*mut c_void, c_int, *const c_char);

/// Socket protector callback type: (context, fd). Return 0 on success.
/// Hosts use this to exempt the tunnel's TCP sockets from VPN routing
/// (Android `VpnService.protect(int fd)`).
pub type WgTcpTunnelSocketProtectorFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

// ---------------------------------------------------------------------------
// Global state (handle table, logger, last error)
// ---------------------------------------------------------------------------

struct ClientHandle {
    thread: std::thread::JoinHandle<()>,
    shutdown: CancellationToken,
    reconnect_tx: mpsc::UnboundedSender<()>,
    local_port: u16,
    /// Socket protector registered by the host after start; read lazily at
    /// dial time so every freshly created TCP socket is protected even when
    /// connections open after registration (Android VPN routing exemption).
    protector: Arc<Mutex<Option<SocketProtectorEntry>>>,
}

struct SocketProtectorEntry {
    context: AtomicPtr<c_void>,
    f: WgTcpTunnelSocketProtectorFn,
}

#[derive(Default)]
struct CapiState {
    clients: HashMap<c_int, ClientHandle>,
    next_handle: c_int,
    last_error: String,
    logger_fn: Option<WgTcpTunnelLoggerFn>,
    logger_context: AtomicPtr<c_void>,
    log_file: Option<std::fs::File>,
}

impl CapiState {
    fn new() -> Self {
        Self {
            clients: HashMap::new(),
            next_handle: 1,
            last_error: String::new(),
            logger_fn: None,
            logger_context: AtomicPtr::new(std::ptr::null_mut()),
            log_file: None,
        }
    }
}

static STATE: std::sync::LazyLock<Mutex<CapiState>> =
    std::sync::LazyLock::new(|| Mutex::new(CapiState::new()));

fn lock_state() -> std::sync::MutexGuard<'static, CapiState> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Forward a log line to the registered C callback and/or log file. The
/// callback pointer is copied out under the lock so the C callback can safely
/// re-enter the API without deadlocking.
fn log_line(level: c_int, message: &str) {
    let (logger_fn, context) = {
        let state = lock_state();
        (
            state.logger_fn,
            state.logger_context.load(Ordering::Relaxed),
        )
    };
    if let Some(f) = logger_fn {
        if let Ok(cmsg) = CString::new(message) {
            // SAFETY: `f` was registered by the host and `cmsg` outlives the
            // call; the pointer is valid for the duration of the callback.
            unsafe { f(context, level, cmsg.as_ptr()) };
        }
    }
    let mut state = lock_state();
    if let Some(file) = state.log_file.as_mut() {
        use std::io::Write;
        let _ = writeln!(file, "[{}] {message}", if level == 0 { "INFO" } else { "ERROR" });
        let _ = file.flush();
    }
}

fn set_last_error(error: String) {
    lock_state().last_error = error;
}

// ---------------------------------------------------------------------------
// Minimal tracing subscriber bridging crate logs to the C logger
// ---------------------------------------------------------------------------

struct CapiSubscriber {
    span_counter: AtomicU64,
}

impl Subscriber for CapiSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _attrs: &span::Attributes<'_>) -> Id {
        Id::from_u64(self.span_counter.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let level = match *event.metadata().level() {
            Level::ERROR | Level::WARN => 1,
            _ => 0,
        };
        let mut visitor = MessageCollector(String::new());
        event.record(&mut visitor);
        let line = visitor.0;
        if !line.is_empty() {
            log_line(level, &line);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

struct MessageCollector(String);

impl Visit for MessageCollector {
    fn record_debug(&mut self, field: &field::Field, value: &dyn std::fmt::Debug) {
        self.append(field, &format!("{value:?}"));
    }

    fn record_str(&mut self, field: &field::Field, value: &str) {
        self.append(field, value);
    }

    fn record_i64(&mut self, field: &field::Field, value: i64) {
        self.append(field, &value.to_string());
    }

    fn record_u64(&mut self, field: &field::Field, value: u64) {
        self.append(field, &value.to_string());
    }

    fn record_bool(&mut self, field: &field::Field, value: bool) {
        self.append(field, &value.to_string());
    }
}

impl MessageCollector {
    fn append(&mut self, field: &field::Field, value: &str) {
        if field.name() == "message" {
            if !self.0.is_empty() {
                self.0.push(' ');
            }
            self.0.push_str(value);
        } else {
            self.0.push(' ');
            self.0.push_str(field.name());
            self.0.push('=');
            self.0.push_str(value);
        }
    }
}

/// Install the logging bridge. Safe to call multiple times (later calls are
/// no-ops); the callback pointer itself is read at log time so re-registering
/// a logger works without reinstalling the subscriber.
fn install_subscriber() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = tracing::subscriber::set_global_default(CapiSubscriber {
            span_counter: AtomicU64::new(1),
        });
    });
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn cstr<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a NUL-terminated string for the duration of
    // the call (documented in wgtcptunnel.h).
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}

/// Allocate a NUL-terminated copy with `malloc` so the caller's `free()`
/// matches. Returns NULL on allocation failure (or empty input).
fn cstring_malloc(s: &str) -> *mut c_char {
    if s.is_empty() {
        return std::ptr::null_mut();
    }
    // SAFETY: plain malloc + memcpy of a byte slice plus terminator.
    unsafe {
        let bytes = s.as_bytes();
        let buf = libc::malloc(bytes.len() + 1) as *mut u8;
        if buf.is_null() {
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
        *buf.add(bytes.len()) = 0;
        buf as *mut c_char
    }
}

fn build_ws_uri(host: &str, port: u16, use_tls: bool) -> io::Result<http::Uri> {
    let scheme = if use_tls { "wss" } else { "ws" };
    // IPv6 literal hosts need brackets in the authority.
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    format!("{scheme}://{authority}/")
        .parse()
        .map_err(|e: http::uri::InvalidUri| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("bad WS URI: {e}"))
        })
}

// ---------------------------------------------------------------------------
// Start plumbing
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn start_client(
    destination: *const c_char,
    use_web_socket: bool,
    use_tls: bool,
    tcp_keep_alive: c_int,
    app_keep_alive: c_int,
    listen_port: c_int,
    timeouts: *const WgTcpTunnelTimeoutConfig,
    tls_config: Option<&WgTcpTunnelTlsConfig>,
    routing_id: u16,
) -> c_int {
    let result = (|| -> io::Result<ClientHandle> {
        let destination = cstr(destination).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "destination is null")
        })?;
        let endpoint: TcpEndpoint = destination
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let host = endpoint.host.clone();

        let transport = match (use_tls, use_web_socket) {
            (true, true) => Transport::Wss,
            (true, false) => Transport::Tls,
            (false, true) => Transport::WebSocket,
            (false, false) => Transport::Raw,
        };

        // Timeout defaults mirror the C++ client's defaults when NULL.
        let (connect_t, read_t, write_t, handshake_t) = if timeouts.is_null() {
            (10, 30, 30, 10)
        } else {
            // SAFETY: caller passes either NULL or a valid struct pointer
            // (documented in wgtcptunnel.h).
            let t = unsafe { &*timeouts };
            (
                t.connect_timeout.max(0),
                t.read_timeout.max(0),
                t.write_timeout.max(0),
                t.handshake_timeout.max(0),
            )
        };

        let ca_pem = tls_config
            .and_then(|c| cstr(c.ca_certificate))
            .map(str::to_string);

        // The protector is registered after start returns (the C ABI has no
        // context parameter), so share a mutable slot that the dial loop
        // reads on every new connection.
        let protector: Arc<Mutex<Option<SocketProtectorEntry>>> = Arc::new(Mutex::new(None));
        let protector_for_cfg = protector.clone();
        let socket_protector = SocketProtector(Some(Arc::new(move |fd: c_int| -> bool {
            let entry = protector_for_cfg
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            match entry.as_ref() {
                Some(entry) => {
                    let f = entry.f;
                    let ctx = entry.context.load(Ordering::Relaxed);
                    // SAFETY: `f` was registered by the host and the context
                    // pointer must remain valid until the protector is
                    // cleared (documented in wgtcptunnel.h).
                    unsafe { f(ctx, fd) == 0 }
                }
                None => true,
            }
        })));

        let cfg = Udp2TcpConfig {
            src_udp: SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                if listen_port > 0 { listen_port as u16 } else { 0 },
            ),
            dst_host: endpoint.host.clone(),
            dst_port: endpoint.port,
            dst_hostname: Some(host.clone()),
            transport,
            tcp_keep_alive: if tcp_keep_alive > 0 {
                Some(tcp_keep_alive as u32)
            } else {
                None
            },
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_queue_size: DEFAULT_MAX_QUEUE_SIZE,
            routing_id: if routing_id > 0 { Some(routing_id) } else { None },
            warmup: false,
            ws_headers: Vec::new(), // no Access headers; auth is WG/AWG only
            ws_uri: build_ws_uri(&host, endpoint.port, use_tls)?,
            socket_protector,
            connect_timeout: Some(Duration::from_secs(connect_t as u64)),
            read_timeout: Some(Duration::from_secs(read_t as u64)),
            write_timeout: Some(Duration::from_secs(write_t as u64)),
            handshake_timeout: Some(Duration::from_secs(handshake_t as u64)),
            app_keep_alive: if app_keep_alive > 0 {
                Some(Duration::from_secs(app_keep_alive as u64))
            } else {
                None
            },
        };

        let tls_bundle = if transport.uses_tls() {
            let params = ClientTlsParams {
                ca_pem,
                allow_self_signed: tls_config.is_some_and(|c| c.allow_self_signed != 0),
                skip_verification: tls_config.is_some_and(|c| c.skip_verification != 0),
                server_name: host.clone(),
            };
            Some(Arc::new(build_client_with_params(&params)?))
        } else {
            None
        };

        // Bind the UDP listener on a fresh current-thread runtime so we can
        // report the local port before the background thread starts.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let udp = runtime.block_on(udp2tcp::bind_udp(&cfg))?;
        let local_port = udp.local_addr()?.port();

        let shutdown = CancellationToken::new();
        let shutdown_thread = shutdown.clone();
        let (reconnect_tx, reconnect_rx) = mpsc::unbounded_channel();
        let thread = std::thread::Builder::new()
            .name("wgtt-client".to_string())
            .spawn(move || {
                let _ = runtime.block_on(udp2tcp::run_loop(
                    udp, cfg, tls_bundle, shutdown_thread, reconnect_rx,
                ));
            })?;

        Ok(ClientHandle {
            thread,
            shutdown,
            reconnect_tx,
            local_port,
            protector,
        })
    })();

    match result {
        Ok(client) => {
            let mut state = lock_state();
            let handle = state.next_handle;
            state.next_handle = if state.next_handle == c_int::MAX {
                1
            } else {
                state.next_handle + 1
            };
            let local_port = client.local_port;
            state.clients.insert(handle, client);
            drop(state);
            log_line(
                0,
                &format!("wgtcptunnel: Started with handle {handle}, local port {local_port}"),
            );
            handle
        }
        Err(e) => {
            set_last_error(format!("Failed to start: {e}"));
            log_line(1, &format!("wgtcptunnel: failed to start: {e}"));
            -1
        }
    }
}

// ---------------------------------------------------------------------------
// Exported C functions
// ---------------------------------------------------------------------------

/// Set the logger callback for wg-tcp-tunnel.
///
/// # Safety
/// `context` is an opaque pointer handed back to `logger` verbatim; it must
/// remain valid while the callback is installed.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelSetLogger(
    context: *mut c_void,
    logger: Option<WgTcpTunnelLoggerFn>,
) {
    install_subscriber();
    let mut state = lock_state();
    state.logger_context.store(context, Ordering::Relaxed);
    state.logger_fn = logger;
}

/// Enable/disable file logging. Returns 0 on success, -1 on error.
///
/// # Safety
/// `file_path` must be NULL or a NUL-terminated string valid for the call.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelSetLogFile(file_path: *const c_char) -> c_int {
    install_subscriber();
    use std::io::Write;
    let mut state = lock_state();
    state.log_file = None;
    let Some(path) = cstr(file_path) else {
        return 0;
    };
    match std::fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut file) => {
            let _ = file.write_all(b"\n=== WgTcpTunnel Log Session Started ===\n");
            let _ = file.flush();
            state.log_file = Some(file);
            0
        }
        Err(_) => -1,
    }
}

/// Start the wg-tcp-tunnel client (legacy API - uses default timeouts).
///
/// # Safety
/// `destination` must be a NUL-terminated "host:port" string valid for the
/// call.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelStart(
    destination: *const c_char,
    use_web_socket: c_int,
    tcp_keep_alive: c_int,
    app_keep_alive: c_int,
    listen_port: c_int,
) -> c_int {
    wgtcptunnelStartWithTimeouts(
        destination,
        use_web_socket,
        tcp_keep_alive,
        app_keep_alive,
        listen_port,
        std::ptr::null(),
        0,
    )
}

/// Start the wg-tcp-tunnel client with timeout configuration.
///
/// # Safety
/// `destination` must be a NUL-terminated "host:port" string; `timeouts`
/// must be NULL or a valid struct pointer for the call.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelStartWithTimeouts(
    destination: *const c_char,
    use_web_socket: c_int,
    tcp_keep_alive: c_int,
    app_keep_alive: c_int,
    listen_port: c_int,
    timeouts: *const WgTcpTunnelTimeoutConfig,
    routing_id: u16,
) -> c_int {
    start_client(
        destination,
        use_web_socket != 0,
        false,
        tcp_keep_alive,
        app_keep_alive,
        listen_port,
        timeouts,
        None,
        routing_id,
    )
}

/// Start the wg-tcp-tunnel client with TLS and timeout configuration.
///
/// # Safety
/// `destination` must be a NUL-terminated "host:port" string; `timeouts` and
/// `tls_config` must be NULL or valid struct pointers for the call.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelStartWithTls(
    destination: *const c_char,
    use_web_socket: c_int,
    tcp_keep_alive: c_int,
    app_keep_alive: c_int,
    listen_port: c_int,
    timeouts: *const WgTcpTunnelTimeoutConfig,
    tls_config: *const WgTcpTunnelTlsConfig,
    routing_id: u16,
) -> c_int {
    let use_tls = !tls_config.is_null() && {
        // SAFETY: caller passes either NULL or a valid struct pointer.
        unsafe { (*tls_config).use_tls != 0 }
    };
    start_client(
        destination,
        use_web_socket != 0,
        use_tls,
        tcp_keep_alive,
        app_keep_alive,
        listen_port,
        timeouts,
        // SAFETY: caller passes either NULL or a valid struct pointer.
        if tls_config.is_null() {
            None
        } else {
            Some(unsafe { &*tls_config })
        },
        routing_id,
    )
}

/// Stop a running wg-tcp-tunnel client.
#[no_mangle]
pub extern "C" fn wgtcptunnelStop(handle: c_int) {
    let client = lock_state().clients.remove(&handle);
    if let Some(client) = client {
        client.shutdown.cancel();
        let _ = client.thread.join();
        log_line(0, &format!("wgtcptunnel: Stopped handle {handle}"));
    }
}

/// Get the local port assigned to a running wg-tcp-tunnel client.
#[no_mangle]
pub extern "C" fn wgtcptunnelGetLocalPort(handle: c_int) -> c_int {
    lock_state()
        .clients
        .get(&handle)
        .map_or(-1, |c| c_int::from(c.local_port))
}

/// Register (or clear, with NULL fn) the socket protector for a running
/// client. The callback runs on the client's worker threads and must be
/// thread-safe; `context` is handed back verbatim and must remain valid
/// until the protector is cleared or the client is stopped.
///
/// # Safety
/// `context` is an opaque pointer handed to `fn` verbatim; it must remain
/// valid while the protector is installed. `fn` may be NULL to clear.
#[no_mangle]
pub unsafe extern "C" fn wgtcptunnelSetSocketProtector(
    handle: c_int,
    context: *mut c_void,
    f: Option<WgTcpTunnelSocketProtectorFn>,
) {
    let state = lock_state();
    if let Some(client) = state.clients.get(&handle) {
        *client
            .protector
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = f.map(|f| SocketProtectorEntry {
            context: AtomicPtr::new(context),
            f,
        });
        drop(state);
        if f.is_some() {
            log_line(0, &format!("wgtcptunnel: Socket protector registered for handle {handle}"));
        } else {
            log_line(0, &format!("wgtcptunnel: Socket protector cleared for handle {handle}"));
        }
    }
}

/// Get the last error message (malloc'd; caller frees with free()).
#[no_mangle]
pub extern "C" fn wgtcptunnelGetLastError() -> *mut c_char {
    let error = lock_state().last_error.clone();
    cstring_malloc(&error)
}

/// Signal a running client to reconnect (drops all TCP sessions; the local
/// UDP port stays unchanged).
#[no_mangle]
pub extern "C" fn wgtcptunnelReconnect(handle: c_int) {
    let state = lock_state();
    if let Some(client) = state.clients.get(&handle) {
        let _ = client.reconnect_tx.send(());
        drop(state);
        log_line(0, &format!("wgtcptunnel: Reconnect requested for handle {handle}"));
    }
}

/// Get the wg-tcp-tunnel version string (malloc'd; caller frees with free()).
#[no_mangle]
pub extern "C" fn wgtcptunnelVersion() -> *mut c_char {
    cstring_malloc(concat!(env!("CARGO_PKG_VERSION"), "-rust"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, feature = "capi"))]
mod tests {
    use super::*;
    use clap::Parser;
    use std::sync::atomic::AtomicU32;
    use tokio::net::UdpSocket as TokioUdp;

    use crate::cli::Cli;

    async fn start_server(wg_addr: SocketAddr) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (socket, _) = match listener.accept().await {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let dst = wg_addr;
                tokio::spawn(async move {
                    let _ = serve_one(socket, dst).await;
                });
            }
        });
        addr
    }

    async fn serve_one(mut socket: tokio::net::TcpStream, dst: SocketAddr) -> io::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let udp = Arc::new(TokioUdp::bind("127.0.0.1:0").await?);
        udp.connect(dst).await?;
        let (mut reader, mut writer) = socket.split();
        let udp_w = udp.clone();
        let t2u = async move {
            loop {
                let mut hdr = [0u8; 8];
                reader.read_exact(&mut hdr).await?;
                let h = crate::frame::Header::from_bytes(&hdr);
                if !h.is_valid() || h.is_control() {
                    continue;
                }
                let mut body = vec![0u8; h.length as usize];
                reader.read_exact(&mut body).await?;
                udp_w.send(&body).await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), io::Error>(())
        };
        let u2t = async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let n = udp.recv(&mut buf).await?;
                writer.write_all(&buf[..n]).await?;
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

    #[test]
    fn start_stop_and_local_port() {
        // Bind a stand-in UDP destination and keep a multi-thread runtime
        // alive for the mini TCP server (a current-thread runtime would be
        // dropped as soon as block_on returns, killing the accept loop).
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let wg_sock = rt.block_on(TokioUdp::bind("127.0.0.1:0")).unwrap();
        let wg_addr = wg_sock.local_addr().unwrap();
        let tcp_addr = rt.block_on(start_server(wg_addr));

        let dest = CString::new(format!("127.0.0.1:{}", tcp_addr.port())).unwrap();
        // SAFETY: dest is a NUL-terminated CString alive for the call.
        let handle = unsafe {
            wgtcptunnelStartWithTimeouts(
                dest.as_ptr(),
                0, // raw TCP
                0, // no tcp keepalive
                1, // app keepalive 1s
                0, // auto-assign
                std::ptr::null(),
                0,
            )
        };
        assert!(handle > 0, "start should succeed");

        let port = wgtcptunnelGetLocalPort(handle);
        assert!(port > 0);

        // Send a datagram through the tunnel and expect it at the stand-in.
        let payload = vec![0x42u8; 64];
        rt.block_on(async {
            let probe = TokioUdp::bind("127.0.0.1:0").await.unwrap();
            probe
                .send_to(&payload, SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port as u16))
                .await
                .unwrap();
            let mut buf = vec![0u8; 128];
            tokio::time::timeout(
                Duration::from_secs(5),
                wg_sock.recv_from(&mut buf),
            )
            .await
            .expect("timed out waiting for tunneled datagram")
            .unwrap();
            assert_eq!(&buf[..payload.len()], payload.as_slice());
        });

        // Reconnect must keep the same local port.
        let port_before = wgtcptunnelGetLocalPort(handle);
        wgtcptunnelReconnect(handle);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(wgtcptunnelGetLocalPort(handle), port_before);

        wgtcptunnelStop(handle);
        assert_eq!(wgtcptunnelGetLocalPort(handle), -1, "handle gone after stop");
    }

    #[test]
    fn socket_protector_is_invoked_per_dial() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let wg_sock = rt.block_on(TokioUdp::bind("127.0.0.1:0")).unwrap();
        let wg_addr = wg_sock.local_addr().unwrap();
        let tcp_addr = rt.block_on(start_server(wg_addr));

        let dest = CString::new(format!("127.0.0.1:{}", tcp_addr.port())).unwrap();
        // SAFETY: dest is a NUL-terminated CString alive for the call.
        let handle = unsafe {
            wgtcptunnelStartWithTimeouts(
                dest.as_ptr(),
                0, // raw TCP
                0,
                1, // app keepalive 1s
                0,
                std::ptr::null(),
                0,
            )
        };
        assert!(handle > 0);

        static PROTECTED: AtomicU32 = AtomicU32::new(0);
        unsafe extern "C" fn protector(_ctx: *mut c_void, fd: c_int) -> c_int {
            if fd > 0 {
                PROTECTED.fetch_add(1, Ordering::SeqCst);
            }
            0 // protected
        }
        // SAFETY: protector captures nothing; context stays NULL.
        unsafe { wgtcptunnelSetSocketProtector(handle, std::ptr::null_mut(), Some(protector)) };

        // Trigger a dial by sending a datagram through the tunnel.
        let port = wgtcptunnelGetLocalPort(handle);
        rt.block_on(async {
            let probe = TokioUdp::bind("127.0.0.1:0").await.unwrap();
            probe
                .send_to(&[0x2Au8; 32], SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port as u16))
                .await
                .unwrap();
            let mut buf = vec![0u8; 64];
            tokio::time::timeout(
                Duration::from_secs(5),
                wg_sock.recv_from(&mut buf),
            )
            .await
            .expect("timed out waiting for tunneled datagram")
            .unwrap();
        });
        assert!(
            PROTECTED.load(Ordering::SeqCst) > 0,
            "protector must be called before the TCP dial"
        );

        // SAFETY: clears the protector; context pointer not used afterwards.
        unsafe { wgtcptunnelSetSocketProtector(handle, std::ptr::null_mut(), None) };
        wgtcptunnelStop(handle);
    }

    #[test]
    fn logger_callback_receives_lines() {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        unsafe extern "C" fn sink(_ctx: *mut c_void, _level: c_int, _msg: *const c_char) {
            CALLS.fetch_add(1, Ordering::SeqCst);
        }
        // SAFETY: sink captures nothing and the context pointer stays NULL.
        unsafe { wgtcptunnelSetLogger(std::ptr::null_mut(), Some(sink)) };
        log_line(0, "test line");
        assert!(CALLS.load(Ordering::SeqCst) > 0);
        unsafe { wgtcptunnelSetLogger(std::ptr::null_mut(), None) };
    }

    #[test]
    fn version_and_last_error_are_malloc_backed() {
        let v = wgtcptunnelVersion();
        assert!(!v.is_null());
        // SAFETY: version string is NUL-terminated by construction.
        let s = unsafe { CStr::from_ptr(v) }.to_str().unwrap();
        assert!(s.contains("rust"));
        // SAFETY: returned buffer was malloc'd.
        unsafe { libc::free(v as *mut c_void) };

        // Failed start sets last error.
        let dest = CString::new("not-an-endpoint").unwrap();
        // SAFETY: dest is a NUL-terminated CString alive for the call.
        let h = unsafe { wgtcptunnelStart(dest.as_ptr(), 0, 0, 0, 0) };
        assert!(h < 0);
        let e = wgtcptunnelGetLastError();
        assert!(!e.is_null());
        // SAFETY: error string is NUL-terminated by construction.
        let s = unsafe { CStr::from_ptr(e) }.to_str().unwrap();
        assert!(!s.is_empty());
        // SAFETY: returned buffer was malloc'd.
        unsafe { libc::free(e as *mut c_void) };
    }

    #[test]
    fn tls_start_succeeds_and_stops() {
        // A TLS client starts lazily (it only dials when the first datagram
        // arrives), so StartWithTls must return a live handle with a local
        // port; the transport handshake failure surfaces later per-packet.
        let dest = CString::new("127.0.0.1:1").unwrap();
        let tls = WgTcpTunnelTlsConfig {
            use_tls: 1,
            ca_certificate: std::ptr::null(),
            allow_self_signed: 0,
            skip_verification: 0,
        };
        // SAFETY: dest is a NUL-terminated CString; tls is a valid struct.
        let h = unsafe {
            wgtcptunnelStartWithTls(
                dest.as_ptr(),
                1, // websocket
                0,
                0,
                0,
                std::ptr::null(),
                &tls,
                4430,
            )
        };
        assert!(h > 0, "start must not fail synchronously");
        assert!(wgtcptunnelGetLocalPort(h) > 0);
        wgtcptunnelStop(h);
        assert_eq!(wgtcptunnelGetLocalPort(h), -1);
    }

    #[test]
    fn cli_parsing_still_works() {
        let cli = Cli::try_parse_from([
            "wg-tcp-tunnel",
            "--src-udp=127.0.0.1:0",
            "--dst-tcp=127.0.0.1:443",
            "--web-socket",
            "--tls",
        ])
        .unwrap();
        assert_eq!(crate::Transport::from_cli(&cli), crate::Transport::Wss);
    }
}
