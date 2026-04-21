//! UDP-over-TCP framing.
//!
//! The wire format is fixed by the C++ implementation
//! (`Src/wg-tcp-tunnel/src/utils.hpp`, `struct header`):
//!
//! ```c
//! struct header {
//!     uint16_t src_port;
//!     uint16_t dst_port;
//!     uint16_t length;
//!     uint16_t crc16;  // CRC-16/ARC over the first 6 bytes
//! };
//! ```
//!
//! Fields are written verbatim from memory via `reinterpret_cast`, i.e. in
//! host byte order. Every deployment target (x86_64 / aarch64) is
//! little-endian, so we encode/decode as little-endian unconditionally.
//!
//! A "control" packet carries `length == 0` with no payload and is used as an
//! application-level keep-alive.

use std::io;

use crc::{Crc, CRC_16_ARC};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// On-wire header size.
pub const HEADER_LEN: usize = 8;

/// Max UDP payload length we agree to buffer / accept. WireGuard frames are
/// well below this; the C++ code uses a 64 KiB buffer and rejects anything
/// that doesn't fit into a single `u16` length slot anyway.
pub const MAX_PAYLOAD_LEN: usize = u16::MAX as usize;

/// CRC-16/ARC (poly 0x8005, init 0, reflected, no xor-out), matching Boost's
/// `crc_16_type`. Keep this as a single `const` so the lookup tables are
/// built exactly once.
const CRC16: Crc<u16> = Crc::<u16>::new(&CRC_16_ARC);

/// Parsed UDP-over-TCP header.
///
/// The CRC is computed over the first 6 bytes; the Rust struct carries it as
/// a field so we can emit a byte-for-byte identical representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub src_port: u16,
    pub dst_port: u16,
    pub length: u16,
    pub crc16: u16,
}

impl Header {
    /// Build a fresh header, computing the CRC over the three port/length
    /// fields encoded as little-endian bytes (matches how the C++ struct is
    /// laid out in memory).
    pub fn new(src_port: u16, dst_port: u16, length: u16) -> Self {
        let mut buf = [0u8; 6];
        buf[0..2].copy_from_slice(&src_port.to_le_bytes());
        buf[2..4].copy_from_slice(&dst_port.to_le_bytes());
        buf[4..6].copy_from_slice(&length.to_le_bytes());
        let crc16 = CRC16.checksum(&buf);
        Self {
            src_port,
            dst_port,
            length,
            crc16,
        }
    }

    /// A keep-alive / control header (`length == 0`).
    pub fn control() -> Self {
        Self::new(0, 0, 0)
    }

    /// `true` if the CRC in the header matches what we'd compute over the
    /// ports and length.
    pub fn is_valid(&self) -> bool {
        let expected = {
            let mut buf = [0u8; 6];
            buf[0..2].copy_from_slice(&self.src_port.to_le_bytes());
            buf[2..4].copy_from_slice(&self.dst_port.to_le_bytes());
            buf[4..6].copy_from_slice(&self.length.to_le_bytes());
            CRC16.checksum(&buf)
        };
        expected == self.crc16
    }

    pub fn is_control(&self) -> bool {
        self.length == 0
    }

    /// Serialise to 8 bytes in native (little-endian) layout.
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..2].copy_from_slice(&self.src_port.to_le_bytes());
        out[2..4].copy_from_slice(&self.dst_port.to_le_bytes());
        out[4..6].copy_from_slice(&self.length.to_le_bytes());
        out[6..8].copy_from_slice(&self.crc16.to_le_bytes());
        out
    }

    /// Parse 8 bytes; never fails (validity must be checked via
    /// [`Header::is_valid`]).
    pub fn from_bytes(buf: &[u8; HEADER_LEN]) -> Self {
        Self {
            src_port: u16::from_le_bytes([buf[0], buf[1]]),
            dst_port: u16::from_le_bytes([buf[2], buf[3]]),
            length: u16::from_le_bytes([buf[4], buf[5]]),
            crc16: u16::from_le_bytes([buf[6], buf[7]]),
        }
    }
}

/// Read exactly 8 bytes and decode a header.
pub async fn read_header<R>(reader: &mut R) -> io::Result<Header>
where
    R: AsyncRead + Unpin,
{
    let mut buf = [0u8; HEADER_LEN];
    reader.read_exact(&mut buf).await?;
    Ok(Header::from_bytes(&buf))
}

/// Write a single framed UDP packet (header + payload) to the peer.
///
/// The header's `length` is the payload length; if `payload` is empty this
/// emits a control keep-alive.
pub async fn write_frame<W>(
    writer: &mut W,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("payload too large: {} bytes", payload.len()),
        ));
    }
    let hdr = Header::new(src_port, dst_port, payload.len() as u16);
    let hdr_bytes = hdr.to_bytes();
    if payload.is_empty() {
        writer.write_all(&hdr_bytes).await?;
    } else {
        // Send as two writes; TCP_NODELAY + small headers means the kernel
        // generally coalesces these into one segment anyway. Using a single
        // vectored write or a small scratch buffer would be marginally
        // better; keep it simple and correct.
        writer.write_all(&hdr_bytes).await?;
        writer.write_all(payload).await?;
    }
    writer.flush().await?;
    Ok(())
}

/// Encode a single framed UDP packet into a fresh `Vec<u8>`. Useful for
/// transports that require a single buffer per write (e.g. WebSocket binary
/// messages).
pub fn encode_frame(src_port: u16, dst_port: u16, payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("payload too large: {} bytes", payload.len()),
        ));
    }
    let hdr = Header::new(src_port, dst_port, payload.len() as u16);
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&hdr.to_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode a complete framed packet from a buffer. Returns
/// `(header, payload_range)` where `payload_range` is a sub-slice of `buf`.
///
/// Used by the WebSocket paths where every binary message is a complete
/// packet.
pub fn decode_frame(buf: &[u8]) -> io::Result<(Header, &[u8])> {
    if buf.len() < HEADER_LEN {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short frame: missing header",
        ));
    }
    let mut hdr_buf = [0u8; HEADER_LEN];
    hdr_buf.copy_from_slice(&buf[..HEADER_LEN]);
    let hdr = Header::from_bytes(&hdr_buf);
    if !hdr.is_valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid UDP header CRC",
        ));
    }
    let expected_total = HEADER_LEN + hdr.length as usize;
    if buf.len() < expected_total {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "truncated frame: got {} bytes, expected {}",
                buf.len(),
                expected_total
            ),
        ));
    }
    Ok((hdr, &buf[HEADER_LEN..expected_total]))
}

/// Encode a 2-byte big-endian routing identifier (UDP port) for the
/// routing-mode preamble.
pub fn routing_id_bytes(port: u16) -> [u8; 2] {
    port.to_be_bytes()
}

/// Decode the routing preamble.
pub fn routing_id_from_bytes(buf: [u8; 2]) -> u16 {
    u16::from_be_bytes(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_header_validates() {
        let h = Header::control();
        assert!(h.is_valid());
        assert!(h.is_control());
        assert_eq!(h.length, 0);
    }

    #[test]
    fn header_roundtrips_bytes() {
        let h = Header::new(1234, 51820, 1420);
        let b = h.to_bytes();
        let h2 = Header::from_bytes(&b);
        assert_eq!(h, h2);
        assert!(h2.is_valid());
    }

    #[test]
    fn header_detects_corruption() {
        let h = Header::new(51820, 51820, 1024);
        let mut b = h.to_bytes();
        b[0] ^= 0x01; // flip a bit
        let h2 = Header::from_bytes(&b);
        assert!(!h2.is_valid());
    }

    #[test]
    fn crc16_arc_known_vector() {
        // Boost::crc_16_type over "123456789" is 0xBB3D (CRC-16/ARC).
        let out = CRC16.checksum(b"123456789");
        assert_eq!(out, 0xBB3D);
    }

    #[test]
    fn encode_decode_frame_with_payload() {
        let payload = b"hello wireguard";
        let buf = encode_frame(1234, 51820, payload).unwrap();
        assert_eq!(buf.len(), HEADER_LEN + payload.len());
        let (hdr, body) = decode_frame(&buf).unwrap();
        assert_eq!(hdr.src_port, 1234);
        assert_eq!(hdr.dst_port, 51820);
        assert_eq!(hdr.length as usize, payload.len());
        assert_eq!(body, payload);
    }

    #[test]
    fn decode_rejects_short_buffer() {
        let err = decode_frame(&[0u8; 4]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn decode_rejects_bad_crc() {
        let mut buf = encode_frame(1, 2, b"x").unwrap();
        buf[6] ^= 0xff;
        let err = decode_frame(&buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn routing_id_is_big_endian() {
        // Matches `session_raw::do_read_routing_id_handler` which treats
        // the two bytes as a big-endian u16.
        assert_eq!(routing_id_bytes(0x1234), [0x12, 0x34]);
        assert_eq!(routing_id_from_bytes([0x12, 0x34]), 0x1234);
    }

    #[tokio::test]
    async fn async_read_write_roundtrip() {
        use tokio::io::duplex;

        let (mut a, mut b) = duplex(1024);
        let payload = b"udp-over-tcp".to_vec();
        let src = 51820u16;
        let dst = 12345u16;

        let writer = async move {
            write_frame(&mut a, src, dst, &payload).await.unwrap();
            write_frame(&mut a, src, dst, b"").await.unwrap(); // control
            payload
        };
        let reader = async move {
            let hdr = read_header(&mut b).await.unwrap();
            assert!(hdr.is_valid());
            assert_eq!(hdr.src_port, src);
            assert_eq!(hdr.dst_port, dst);
            assert_eq!(hdr.length as usize, 12);
            let mut buf = vec![0u8; hdr.length as usize];
            tokio::io::AsyncReadExt::read_exact(&mut b, &mut buf)
                .await
                .unwrap();

            let hdr2 = read_header(&mut b).await.unwrap();
            assert!(hdr2.is_valid());
            assert!(hdr2.is_control());
            buf
        };
        let (sent, received) = tokio::join!(writer, reader);
        assert_eq!(sent, received);
    }
}
