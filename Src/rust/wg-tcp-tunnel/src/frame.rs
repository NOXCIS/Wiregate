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

use std::io::{self, IoSlice};

use bytes::{Buf, Bytes, BytesMut};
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
    // Try to emit header + payload in one vectored write so they share a
    // single syscall / TLS record; writers without native support degrade to
    // the old sequential behaviour through the retry loop.
    let total_len = HEADER_LEN + payload.len();
    let mut bufs = [IoSlice::new(&hdr_bytes), IoSlice::new(payload)];
    let mut written = 0usize;
    while written < total_len {
        let n = writer.write_vectored(&bufs).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write frame",
            ));
        }
        written += n;
        if written < total_len && written < HEADER_LEN {
            bufs = [IoSlice::new(&hdr_bytes[written..]), IoSlice::new(payload)];
        } else if written < total_len {
            bufs = [IoSlice::new(&payload[written - HEADER_LEN..]), IoSlice::new(&[])];
        }
    }
    writer.flush().await?;
    Ok(())
}

/// Append a framed UDP packet to an existing buffer without allocating a
/// fresh container. Batching senders use this to coalesce several frames
/// into one write (raw TCP) or one WebSocket binary message.
pub fn append_frame(
    buf: &mut BytesMut,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("payload too large: {} bytes", payload.len()),
        ));
    }
    let hdr = Header::new(src_port, dst_port, payload.len() as u16);
    buf.reserve(HEADER_LEN + payload.len());
    buf.extend_from_slice(&hdr.to_bytes());
    buf.extend_from_slice(payload);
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

/// Decode a complete framed packet from a single buffer. Returns
/// `(header, payload_range)` where `payload_range` is a sub-slice of `buf`.
///
/// This is the one-shot form: `buf` must hold exactly one complete frame.
/// Transport paths that must cope with arbitrary byte chunking (WebSocket
/// messages re-chunked by a proxy edge) should use [`FrameDecoder`], which
/// treats the input as a byte stream and reassembles split frames.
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

/// One reassembled UDP-over-TCP datagram from a [`FrameDecoder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datagram {
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: Bytes,
}

impl Datagram {
    /// A control / keep-alive frame carries `length == 0` and no payload.
    pub fn is_control(&self) -> bool {
        self.payload.is_empty()
    }
}

/// Cap on bytes buffered between incoming chunks. One maximum-size datagram
/// is `HEADER_LEN + u16::MAX == 65543` bytes and the WebSocket layer allows
/// at most 128 KiB per message, so a healthy stream never needs more than
/// ~192 KiB here; 256 KiB bounds adversarial growth while leaving headroom.
pub const MAX_DECODER_BUFFER: usize = 256 * 1024;

/// Incremental frame decoder for transports where the incoming bytes are not
/// aligned to frame boundaries (e.g. WebSocket messages re-chunked by a
/// Cloudflare `tcp://` ingress).
///
/// Feed chunks with [`push`](FrameDecoder::push), then drain with
/// [`try_next`](FrameDecoder::try_next) until it returns `None`; leftover
/// bytes are retained for the next chunk. A frame split across any number of
/// chunks (including header-only chunks and `length == 0` control frames) is
/// reassembled before it is returned.
///
/// The buffer is bounded by [`MAX_DECODER_BUFFER`]; `push` returns
/// `Err(io::ErrorKind::Other)` (after resetting the buffer) if a chunk would
/// exceed it. A header whose CRC does not validate means the stream is
/// misaligned (mirroring the raw-TCP path's drop-a-byte resync): the decoder
/// discards one byte and re-scans, counting discarded bytes so the caller
/// can log them via [`take_dropped`](FrameDecoder::take_dropped).
pub struct FrameDecoder {
    buf: BytesMut,
    /// Bytes discarded by misalignment resync since the last
    /// [`take_dropped`](FrameDecoder::take_dropped).
    dropped: u64,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self {
            buf: BytesMut::new(),
            dropped: 0,
        }
    }

    /// Number of bytes currently buffered (not yet consumed by
    /// [`try_next`](FrameDecoder::try_next)).
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// Append a chunk of stream bytes. Returns `Err(io::ErrorKind::Other)`
    /// (and resets the buffer to empty) if the buffered size would exceed
    /// [`MAX_DECODER_BUFFER`].
    pub fn push(&mut self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if self.buf.len() + data.len() > MAX_DECODER_BUFFER {
            self.buf.clear();
            self.dropped = 0;
            return Err(io::Error::other(format!(
                "ws stream buffer exceeded {MAX_DECODER_BUFFER} bytes; dropped buffered data"
            )));
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }

    /// Attempt to decode one complete datagram from the buffered stream.
    ///
    /// - `Some(datagram)`: a frame was reassembled and consumed; call again
    ///   to drain further frames from the same chunk.
    /// - `None`: not enough data for a complete frame yet (or only an
    ///   unterminated stream of bytes that failed header validation and were
    ///   discarded via resync); wait for the next chunk.
    ///
    /// Never panics on arbitrary input.
    pub fn try_next(&mut self) -> Option<Datagram> {
        loop {
            if self.buf.len() < HEADER_LEN {
                return None;
            }
            let mut hdr_buf = [0u8; HEADER_LEN];
            hdr_buf.copy_from_slice(&self.buf[..HEADER_LEN]);
            let hdr = Header::from_bytes(&hdr_buf);
            if !hdr.is_valid() {
                // Misaligned stream (e.g. a chunk that began mid-frame).
                // Mirror the raw-TCP path: resync by dropping one byte.
                self.buf.advance(1);
                self.dropped += 1;
                continue;
            }
            let total = HEADER_LEN + hdr.length as usize;
            if self.buf.len() < total {
                // Frame split across chunks: wait for more data.
                return None;
            }
            let mut frame = self.buf.split_to(total).freeze();
            let _hdr_bytes = frame.split_to(HEADER_LEN);
            return Some(Datagram {
                src_port: hdr.src_port,
                dst_port: hdr.dst_port,
                payload: frame,
            });
        }
    }

    /// Total bytes discarded by misalignment resync since the last call.
    /// The caller should log a warning if this is non-zero.
    pub fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }

    /// Consume exactly 2 buffered bytes as a big-endian routing identifier
    /// (the routing-mode preamble). Returns `None` if fewer than 2 bytes are
    /// available; the bytes are left in the buffer in that case.
    pub fn take_routing_id(&mut self) -> Option<u16> {
        if self.buf.len() < 2 {
            return None;
        }
        let b = self.buf.split_to(2);
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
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
    fn append_frame_matches_encode_and_batches() {
        // A single appended frame must be byte-identical to `encode_frame`.
        let payload = b"batched frame";
        let mut buf = BytesMut::new();
        append_frame(&mut buf, 1234, 51820, payload).unwrap();
        assert_eq!(&buf[..], &encode_frame(1234, 51820, payload).unwrap()[..]);

        // Several appended frames must decode back-to-back from one buffer.
        append_frame(&mut buf, 1, 2, b"second").unwrap();
        append_frame(&mut buf, 0, 0, b"").unwrap(); // control keep-alive

        let (hdr1, body1) = decode_frame(&buf).unwrap();
        let consumed = HEADER_LEN + hdr1.length as usize;
        let (hdr2, body2) = decode_frame(&buf[consumed..]).unwrap();
        let consumed2 = consumed + HEADER_LEN + hdr2.length as usize;
        let (hdr3, body3) = decode_frame(&buf[consumed2..]).unwrap();
        assert_eq!(hdr1.src_port, 1234);
        assert_eq!(body1, &payload[..]);
        assert_eq!(hdr2.src_port, 1);
        assert_eq!(body2, b"second");
        assert!(hdr3.is_control());
        assert!(body3.is_empty());
    }

    #[test]
    fn append_frame_rejects_oversized_payload() {
        let mut buf = BytesMut::new();
        let err =
            append_frame(&mut buf, 1, 2, &[0u8; MAX_PAYLOAD_LEN + 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(buf.is_empty());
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

    #[test]
    fn decoder_one_complete_frame_in_one_message() {
        let mut d = FrameDecoder::new();
        let payload = vec![0xAAu8; 100];
        let msg = encode_frame(1234, 51820, &payload).unwrap();
        d.push(&msg).unwrap();
        let dg = d.try_next().expect("one datagram");
        assert_eq!(dg.src_port, 1234);
        assert_eq!(dg.dst_port, 51820);
        assert_eq!(&dg.payload[..], payload.as_slice());
        assert!(!dg.is_control());
        assert!(d.try_next().is_none());
        assert_eq!(d.buffered(), 0);
        assert_eq!(d.take_dropped(), 0);
    }

    #[test]
    fn decoder_frame_split_across_three_messages() {
        let mut d = FrameDecoder::new();
        let payload = vec![0x5Au8; 200];
        let msg = encode_frame(1111, 2222, &payload).unwrap();

        // Message 1: header only.
        d.push(&msg[..HEADER_LEN]).unwrap();
        assert!(d.try_next().is_none());

        // Message 2: first payload chunk.
        let mid = HEADER_LEN + 50;
        d.push(&msg[HEADER_LEN..mid]).unwrap();
        assert!(d.try_next().is_none());

        // Message 3: rest of the payload.
        d.push(&msg[mid..]).unwrap();
        let dg = d.try_next().expect("reassembled across messages");
        assert_eq!(dg.src_port, 1111);
        assert_eq!(dg.dst_port, 2222);
        assert_eq!(&dg.payload[..], payload.as_slice());
        assert!(d.try_next().is_none());
        assert_eq!(d.buffered(), 0);
        assert_eq!(d.take_dropped(), 0);
    }

    #[test]
    fn decoder_two_frames_in_one_message() {
        let mut d = FrameDecoder::new();
        let p1 = b"first frame".to_vec();
        let p2 = b"second frame payload".to_vec();
        let mut msg = encode_frame(1, 2, &p1).unwrap();
        msg.extend_from_slice(&encode_frame(3, 4, &p2).unwrap());
        d.push(&msg).unwrap();

        let a = d.try_next().expect("first datagram");
        let b = d.try_next().expect("second datagram");
        assert_eq!(a.src_port, 1);
        assert_eq!(a.dst_port, 2);
        assert_eq!(&a.payload[..], p1.as_slice());
        assert_eq!(b.src_port, 3);
        assert_eq!(b.dst_port, 4);
        assert_eq!(&b.payload[..], p2.as_slice());
        assert!(d.try_next().is_none());
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn decoder_control_frame_split_across_messages() {
        let mut d = FrameDecoder::new();
        let ctrl = encode_frame(0, 0, b"").unwrap(); // 8 bytes, length == 0

        // Split the 8-byte control frame across messages.
        d.push(&ctrl[..3]).unwrap();
        assert!(d.try_next().is_none());
        d.push(&ctrl[3..]).unwrap();

        let dg = d.try_next().expect("control frame reassembled");
        assert!(dg.is_control());
        assert!(dg.payload.is_empty());
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn decoder_truncated_and_garbage_input_is_bounded() {
        let mut d = FrameDecoder::new();

        // A valid header whose payload arrives split must wait between
        // chunks, never panic, and keep the buffer below the frame size.
        let payload = vec![0u8; 4096];
        let msg = encode_frame(7, 8, &payload).unwrap();
        d.push(&msg[..HEADER_LEN + 100]).unwrap();
        assert!(d.try_next().is_none());
        assert!(d.buffered() < msg.len());
        d.push(&msg[HEADER_LEN + 100..]).unwrap();
        let dg = d.try_next().expect("frame completed after split");
        assert_eq!(&dg.payload[..], payload.as_slice());

        // Flood of pseudo-random garbage chunks: resync discards it one byte
        // at a time, so the buffer never grows and nothing panics.
        for i in 0..4096u32 {
            let g: Vec<u8> = (0..512u32)
                .map(|j| ((i.wrapping_mul(31)).wrapping_add(j)) as u8)
                .collect();
            d.push(&g).unwrap();
            while let Some(dg) = d.try_next() {
                let _ = dg;
            }
            assert!(d.buffered() <= MAX_DECODER_BUFFER);
        }
        assert!(d.take_dropped() > 0, "garbage must be discarded via resync");

        // Overflow with a pending partial frame resets the buffer.
        d.push(&msg[..HEADER_LEN + 100]).unwrap(); // pending partial frame
        let over_cap = vec![0u8; MAX_DECODER_BUFFER]; // would push past the cap
        let err = d.push(&over_cap).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(d.buffered(), 0);

        // The decoder remains fully usable after the flood and the reset.
        let msg = encode_frame(9, 10, b"still alive").unwrap();
        d.push(&msg).unwrap();
        let dg = d.try_next().expect("clean frame after garbage flood");
        assert_eq!(&dg.payload[..], b"still alive");
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn decoder_resync_counts_dropped_bytes() {
        let mut d = FrameDecoder::new();
        // 3 garbage bytes then a real frame.
        let payload = b"resync works".to_vec();
        let msg = encode_frame(42, 43, &payload).unwrap();
        let mut stream = vec![0xDE, 0xAD, 0xBE];
        stream.extend_from_slice(&msg);
        d.push(&stream).unwrap();
        let dg = d.try_next().expect("frame after misalignment");
        assert_eq!(dg.src_port, 42);
        assert_eq!(&dg.payload[..], payload.as_slice());
        assert_eq!(d.take_dropped(), 3);
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn decoder_take_routing_id_survives_split_preamble() {
        let mut d = FrameDecoder::new();
        assert!(d.take_routing_id().is_none());
        d.push(&[0x12]).unwrap();
        assert!(d.take_routing_id().is_none());
        // Routing id plus bytes of the first real frame in one chunk.
        d.push(&[0x34, 0xAA, 0xBB]).unwrap();
        assert_eq!(d.take_routing_id(), Some(0x1234));
        assert_eq!(d.buffered(), 2);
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
