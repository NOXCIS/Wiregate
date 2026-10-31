// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Transport selection.
//!
//! The C++ binary supports four transport modes:
//!
//! - **Raw** TCP (the default).
//! - **TLS** over TCP.
//! - **WebSocket** over TCP (binary frames).
//! - **WSS** = WebSocket over TLS.
//!
//! The choice is made from the CLI flags (`--tls`, `--web-socket`) before any
//! sessions are spawned; once chosen, the whole process uses the same mode.

use crate::cli::Cli;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Raw,
    Tls,
    WebSocket,
    Wss,
}

impl Transport {
    pub fn from_cli(cli: &Cli) -> Self {
        match (cli.tls, cli.web_socket) {
            (true, true) => Transport::Wss,
            (true, false) => Transport::Tls,
            (false, true) => Transport::WebSocket,
            (false, false) => Transport::Raw,
        }
    }

    pub fn uses_tls(self) -> bool {
        matches!(self, Transport::Tls | Transport::Wss)
    }

    pub fn uses_websocket(self) -> bool {
        matches!(self, Transport::WebSocket | Transport::Wss)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Transport::Raw => "raw",
            Transport::Tls => "tls",
            Transport::WebSocket => "ws",
            Transport::Wss => "wss",
        }
    }
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
