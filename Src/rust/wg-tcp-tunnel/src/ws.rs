//! WebSocket helpers on top of `tokio-tungstenite`.
//!
//! The C++ implementation emits/accepts **binary** WebSocket messages only,
//! each carrying one framed UDP packet (header + optional payload). The Rust
//! side preserves that contract.
//!
//! Client-side custom headers (`-H Name:value`) are attached to the upgrade
//! request. The server echoes nothing back beyond the standard 101 response.

use std::io;

use http::{HeaderName, HeaderValue, Request, Uri};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::protocol::{Message, WebSocketConfig};
use tokio_tungstenite::{accept_async_with_config, client_async_with_config, WebSocketStream};

use crate::cli::parse_http_header;

/// Default tungstenite config - unlimited message/frame sizes to match Boost
/// Beast's default behaviour. WireGuard packets are ~1.2 KiB so the limits
/// rarely matter in practice; we bump them to be safe.
pub fn default_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(8 * 1024 * 1024),
        max_frame_size: Some(8 * 1024 * 1024),
        ..Default::default()
    }
}

/// Build a minimal client upgrade `Request` with any user-supplied headers
/// from `-H Name:value` merged in.
pub fn build_client_request(uri: Uri, extra_headers: &[String]) -> io::Result<Request<()>> {
    use http::header::{CONNECTION, HOST, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};

    let host = uri
        .host()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "WS URI missing host"))?;
    let port_part = match uri.port_u16() {
        Some(p) => format!(":{p}"),
        None => String::new(),
    };

    let key = generate_ws_key();
    let mut builder = Request::builder()
        .method("GET")
        .uri(&uri)
        .header(HOST, format!("{host}{port_part}"))
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_VERSION, "13")
        .header(SEC_WEBSOCKET_KEY, key);

    for h in extra_headers {
        let (name, value) = parse_http_header(h)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let header_name = HeaderName::try_from(name.as_str())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let header_value = HeaderValue::try_from(value.as_str())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        builder = builder.header(header_name, header_value);
    }

    builder
        .body(())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))
}

fn generate_ws_key() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    // tungstenite accepts any 16-byte base64 value; freshness + uniqueness is
    // what RFC 6455 actually requires.
    let mut bytes = [0u8; 16];
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (ns >> (i * 4)) as u8 ^ (i as u8).wrapping_mul(0x9E);
    }
    base64_encode_16(&bytes)
}

fn base64_encode_16(bytes: &[u8; 16]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(24);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Perform a server-side WebSocket handshake on an already-established byte
/// stream (raw TCP or TLS-wrapped).
pub async fn accept<S>(stream: S) -> io::Result<WebSocketStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    accept_async_with_config(stream, Some(default_config()))
        .await
        .map_err(|e| io::Error::new(io::ErrorKind::Other, format!("ws accept: {e}")))
}

/// Perform a client-side WebSocket handshake.
pub async fn connect<S>(
    stream: S,
    uri: Uri,
    extra_headers: &[String],
) -> io::Result<WebSocketStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req = build_client_request(uri, extra_headers)?;
    let (ws, _resp) = client_async_with_config(req, stream, Some(default_config()))
        .await
        .map_err(|e| io::Error::new(io::ErrorKind::Other, format!("ws connect: {e}")))?;
    Ok(ws)
}

/// Coerce a tungstenite read into a binary payload. Text messages are
/// rejected (we never produce them); ping/pong are handled by tungstenite
/// internally. Close ends the stream with `UnexpectedEof`.
pub fn message_into_binary(msg: Message) -> io::Result<Option<Vec<u8>>> {
    match msg {
        Message::Binary(b) => Ok(Some(b.to_vec())),
        Message::Text(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected text WebSocket message",
        )),
        Message::Ping(_) | Message::Pong(_) => Ok(None),
        Message::Frame(_) => Ok(None),
        Message::Close(_) => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "websocket closed",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_request_includes_extra_headers() {
        let uri: Uri = "ws://example.com:9000/".parse().unwrap();
        let req = build_client_request(
            uri,
            &[
                "X-Auth: secret".to_string(),
                "X-Route:  wg0".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(req.headers().get("x-auth").unwrap(), "secret");
        assert_eq!(req.headers().get("x-route").unwrap(), "wg0");
        assert!(req.headers().contains_key("sec-websocket-key"));
    }

    #[test]
    fn client_request_rejects_bad_header() {
        let uri: Uri = "ws://example.com/".parse().unwrap();
        let err = build_client_request(uri, &["nocolon".to_string()]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn base64_16_is_24_chars() {
        let s = base64_encode_16(&[0u8; 16]);
        assert_eq!(s.len(), 24);
        assert!(s.ends_with("="));
    }
}
