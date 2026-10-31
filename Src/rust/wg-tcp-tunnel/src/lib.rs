// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! wg-tcp-tunnel - Rust port of Src/wg-tcp-tunnel (C++ Boost.Asio implementation).
//!
//! This crate provides a UDP-over-TCP tunnel compatible on the wire with the
//! original C++ `wg-tcp-tunnel` binary so it can be deployed side-by-side or as
//! a drop-in replacement inside WireGate.
//!
//! Wire format (must stay byte-for-byte compatible with the C++ server):
//!
//! - Each UDP datagram is framed as an 8-byte header followed by `length`
//!   bytes of payload. The header is a C struct written verbatim via
//!   `reinterpret_cast`, i.e. native-endian `u16` fields on the host. All
//!   deployments are little-endian (x86_64/aarch64), so we encode/decode the
//!   header as little-endian.
//! - The header checksum is `CRC-16/ARC` (poly=0x8005, init=0, reflected,
//!   no final XOR) computed over the first 6 bytes of the header.
//! - Control packets carry `length == 0` and no payload; they are used as
//!   application-level keep-alives.
//! - In routing mode the client sends a 2-byte **big-endian** UDP port
//!   identifier **before** any header; the server consumes the 2 bytes and
//!   uses the port to look up the UDP destination.

pub mod cli;
pub mod frame;
pub mod logging;
pub mod socket;
pub mod tcp2udp;
pub mod tls;
pub mod transport;
pub mod udp2tcp;
pub mod ws;

pub use cli::Cli;
pub use transport::Transport;
