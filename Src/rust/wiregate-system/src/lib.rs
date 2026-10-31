// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Host integration: WireGuard/AmneziaWG commands, traffic statistics, hooks,
//! archives, metrics, and supervised helper processes.

pub mod archive;
pub mod command;
pub mod error;
pub mod fsutil;
pub mod hooks;
pub mod icmp;
pub mod metrics;
pub mod realtime;
pub mod stats;
pub mod telemetry;
pub mod traffic;
pub mod tunnel;
pub mod wg;

pub use archive::{ArchiveManifest, CreatedArchive, VerifiedArchive};
pub use command::{CommandError, CommandOutput, CommandRequest, CommandRunner};
pub use error::{Result, SystemError};
pub use hooks::{validate_hook_script, HookKind, HookStore, HookValidation};
pub use icmp::{PingOutcome, TraceHop};
pub use metrics::{HostInfo, MetricsCollector, SystemStatus};
pub use realtime::{TrafficRate, TrafficRateMonitor, TrafficSnapshot};
pub use stats::{
    compute_transfer_update, parse_show_dump, peer_stat_updates, DumpPeer, InterfaceDump,
    PeerStatUpdate, PeerTransferState, TransferUpdate,
};
pub use traffic::{PeerLimitRequest, TrafficWeirController, WeirEntry, WeirOutcome};
pub use tunnel::{TunnelConfig, TunnelStatus, TunnelSupervisor};
pub use wg::{PeerSetOptions, PeerSyncRequest, WgBackend, WgVariant};
