// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Parsing and accounting for `wg show <iface> dump` output.

use chrono::{DateTime, Duration, Local, TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DumpPeer {
    pub public_key: String,
    pub preshared_key: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub latest_handshake: i64,
    pub transfer_rx: u64,
    pub transfer_tx: u64,
    pub persistent_keepalive: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InterfaceDump {
    pub private_key: String,
    pub public_key: String,
    pub listen_port: u16,
    pub fwmark: String,
    pub peers: Vec<DumpPeer>,
}

impl InterfaceDump {
    pub fn peer(&self, public_key: &str) -> Option<&DumpPeer> {
        self.peers.iter().find(|peer| peer.public_key == public_key)
    }
}

/// Parse `wg show <interface> dump` output.  The first line describes the
/// interface; peer lines follow.  When `with_interface` is set the first field
/// of each peer line is an interface name (`wg show all dump`).
pub fn parse_show_dump(stdout: &str, with_interface: bool) -> InterfaceDump {
    let mut dump = InterfaceDump::default();
    let mut lines = stdout.lines();

    if let Some(header) = lines.next() {
        let fields: Vec<&str> = header.split('\t').collect();
        if fields.len() >= 4 {
            dump.private_key = fields[0].to_string();
            dump.public_key = fields[1].to_string();
            dump.listen_port = fields[2].parse().unwrap_or(0);
            dump.fwmark = fields[3].to_string();
        } else if with_interface && fields.len() >= 5 {
            dump.private_key = fields[1].to_string();
            dump.public_key = fields[2].to_string();
            dump.listen_port = fields[3].parse().unwrap_or(0);
            dump.fwmark = fields[4].to_string();
        }
    }

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields: Vec<&str> = line.split('\t').collect();
        if with_interface && fields.len() >= 9 {
            fields.remove(0);
        }
        if fields.len() < 8 {
            continue;
        }
        dump.peers.push(DumpPeer {
            public_key: fields[0].to_string(),
            preshared_key: fields[1].to_string(),
            endpoint: fields[2].to_string(),
            allowed_ips: fields[3].to_string(),
            latest_handshake: fields[4].parse().unwrap_or(0),
            transfer_rx: fields[5].parse().unwrap_or(0),
            transfer_tx: fields[6].parse().unwrap_or(0),
            persistent_keepalive: fields[7].parse().unwrap_or(0),
        });
    }

    dump
}

/// `wg show all dump` groups peers by interface and prefixes each line with
/// the interface name.  The dump header for `all` is repeated per interface,
/// so this parser uses the interface column to group peers.
pub fn parse_all_dump(stdout: &str) -> std::collections::BTreeMap<String, InterfaceDump> {
    let mut result: std::collections::BTreeMap<String, InterfaceDump> = Default::default();
    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() >= 9 {
            let name = fields[0].to_string();
            let entry = result.entry(name).or_default();
            entry.peers.push(DumpPeer {
                public_key: fields[1].to_string(),
                preshared_key: fields[2].to_string(),
                endpoint: fields[3].to_string(),
                allowed_ips: fields[4].to_string(),
                latest_handshake: fields[5].parse().unwrap_or(0),
                transfer_rx: fields[6].parse().unwrap_or(0),
                transfer_tx: fields[7].parse().unwrap_or(0),
                persistent_keepalive: fields[8].parse().unwrap_or(0),
            });
        }
    }
    result
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferState {
    pub total_receive: f64,
    pub total_sent: f64,
    pub cumu_receive: f64,
    pub cumu_sent: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TransferUpdate {
    pub total_receive: f64,
    pub total_sent: f64,
    pub total_data: f64,
    pub cumu_receive: f64,
    pub cumu_sent: f64,
    pub cumu_data: f64,
}

/// Port of `Configuration._compute_transfer_stat_updates`.
///
/// `wg` reports byte counters since the interface last started.  When the
/// counters go backwards, the interface restarted: the previous totals move
/// into the cumulative columns and the new total starts at the fresh value.
pub fn compute_transfer_update(
    current: &TransferState,
    rx_bytes: u64,
    tx_bytes: u64,
) -> Option<TransferUpdate> {
    let cur_total_receive = rx_bytes as f64 / (1024.0_f64.powi(3));
    let cur_total_sent = tx_bytes as f64 / (1024.0_f64.powi(3));

    let old_total_sent = current.total_sent;
    let old_total_receive = current.total_receive;
    let old_cumu_sent = current.cumu_sent;
    let old_cumu_receive = current.cumu_receive;

    let sent_matches_current =
        (old_total_sent - cur_total_sent).abs() < (old_total_sent - cur_total_receive).abs();
    let recv_matches_current =
        (old_total_receive - cur_total_receive).abs() < (old_total_receive - cur_total_sent).abs();

    let (
        corrected_total_sent,
        corrected_total_receive,
        corrected_cumu_sent,
        corrected_cumu_receive,
    ) = if !sent_matches_current && !recv_matches_current {
        (
            old_total_receive,
            old_total_sent,
            old_cumu_receive,
            old_cumu_sent,
        )
    } else {
        (
            old_total_sent,
            old_total_receive,
            old_cumu_sent,
            old_cumu_receive,
        )
    };

    let mut update = TransferUpdate::default();
    let (total_sent, total_receive) =
        if corrected_total_sent <= cur_total_sent && corrected_total_receive <= cur_total_receive {
            (cur_total_sent, cur_total_receive)
        } else {
            let cumulative_sent = corrected_cumu_sent + corrected_total_sent;
            let cumulative_receive = corrected_cumu_receive + corrected_total_receive;
            update.cumu_sent = cumulative_sent;
            update.cumu_receive = cumulative_receive;
            update.cumu_data = cumulative_sent + cumulative_receive;
            (0.0, 0.0)
        };

    if (current.total_receive - total_receive).abs() > f64::EPSILON
        || (current.total_sent - total_sent).abs() > f64::EPSILON
    {
        update.total_receive = total_receive;
        update.total_sent = total_sent;
        update.total_data = total_receive + total_sent;
    }

    let changed = update.total_receive != 0.0
        || update.total_sent != 0.0
        || update.cumu_receive != 0.0
        || update.cumu_sent != 0.0;
    if !changed {
        // Small transitions (total becomes exactly zero) still need a write.
        if (current.total_receive - total_receive).abs() > f64::EPSILON
            || (current.total_sent - total_sent).abs() > f64::EPSILON
        {
            return Some(update);
        }
        return None;
    }
    Some(update)
}

#[derive(Debug, Clone)]
pub struct PeerTransferState {
    pub public_key: String,
    pub transfer: TransferState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PeerStatUpdate {
    pub public_key: String,
    pub latest_handshake: String,
    pub status: &'static str,
    pub endpoint: String,
    pub transfer: Option<TransferUpdate>,
}

/// Convert one interface dump into the per-peer mutation payload used by the
/// stats sampler.  Peers present in the database but absent from the dump are
/// left untouched, matching Python's `refreshPeersStatsAsync`.
pub fn peer_stat_updates(
    dump: &InterfaceDump,
    stored: &[PeerTransferState],
    now: DateTime<Local>,
) -> Vec<PeerStatUpdate> {
    let mut updates = Vec::new();
    for peer in &dump.peers {
        let handshake = format_handshake(now, peer.latest_handshake);
        let state = stored
            .iter()
            .find(|state| state.public_key == peer.public_key);
        let transfer = state.and_then(|state| {
            compute_transfer_update(&state.transfer, peer.transfer_rx, peer.transfer_tx)
        });
        updates.push(PeerStatUpdate {
            public_key: peer.public_key.clone(),
            latest_handshake: handshake.label,
            status: handshake.status,
            endpoint: if peer.endpoint.is_empty() {
                "(none)".to_string()
            } else {
                peer.endpoint.clone()
            },
            transfer,
        });
    }
    updates
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeStatus {
    pub label: String,
    pub status: &'static str,
}

/// Format the handshake age exactly like Python's `str(timedelta)`.
pub fn format_handshake(now: DateTime<Local>, timestamp: i64) -> HandshakeStatus {
    if timestamp <= 0 {
        return HandshakeStatus {
            label: "No Handshake".to_string(),
            status: "stopped",
        };
    }
    let Some(then) = Local.timestamp_opt(timestamp, 0).single() else {
        return HandshakeStatus {
            label: "No Handshake".to_string(),
            status: "stopped",
        };
    };
    let age = now.signed_duration_since(then);
    HandshakeStatus {
        label: format_timedelta(age),
        status: if age < Duration::minutes(2) {
            "running"
        } else {
            "stopped"
        },
    }
}

fn format_timedelta(delta: Duration) -> String {
    let total = delta.num_seconds().max(0);
    let days = total / 86_400;
    let remainder = total % 86_400;
    let hours = remainder / 3_600;
    let minutes = (remainder % 3_600) / 60;
    let seconds = remainder % 60;
    if days > 0 {
        format!(
            "{days} day{}, {hours}:{minutes:02}:{seconds:02}",
            if days == 1 { "" } else { "s" }
        )
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "privkey\tpubkey\t51820\toff\n\
        peerkey\t(none)\t1.2.3.4:51820\t10.0.0.2/32\t1700000000\t1073741824\t536870912\t25\n";

    #[test]
    fn parses_interface_dump() {
        let dump = parse_show_dump(DUMP, false);
        assert_eq!(dump.listen_port, 51820);
        assert_eq!(dump.peers.len(), 1);
        let peer = &dump.peers[0];
        assert_eq!(peer.public_key, "peerkey");
        assert_eq!(peer.transfer_rx, 1_073_741_824);
        assert_eq!(peer.persistent_keepalive, 25);
    }

    #[test]
    fn parses_all_dump() {
        let raw = "wg0\tpeerkey\t(none)\t1.2.3.4:1\t10.0.0.2/32\t0\t1\t2\t0";
        let parsed = parse_all_dump(raw);
        assert_eq!(parsed["wg0"].peers.len(), 1);
        assert_eq!(parsed["wg0"].peers[0].transfer_tx, 2);
    }

    #[test]
    fn accumulates_on_counter_reset() {
        let current = TransferState {
            total_receive: 1.0,
            total_sent: 2.0,
            cumu_receive: 0.0,
            cumu_sent: 0.0,
        };
        let update = compute_transfer_update(&current, 0, 0).unwrap();
        // Neither stored counter matches the fresh rx/tx directions, so the
        // stored totals are treated as swapped before being accumulated.
        assert_eq!(update.cumu_receive, 2.0);
        assert_eq!(update.cumu_sent, 1.0);
        assert_eq!(update.cumu_data, 3.0);
        assert_eq!(update.total_receive, 0.0);
        assert_eq!(update.total_sent, 0.0);
    }

    #[test]
    fn swaps_counters_when_wg_reports_reversed_direction() {
        let current = TransferState {
            total_receive: 2.0,
            total_sent: 1.0,
            cumu_receive: 0.0,
            cumu_sent: 0.0,
        };
        // rx=1 GiB, tx=2 GiB: the stored receive matches the new tx, so the
        // stored directions were swapped and must be corrected.
        let update = compute_transfer_update(&current, 1 << 30, 2 << 30).unwrap();
        assert_eq!(update.total_sent, 2.0);
        assert_eq!(update.total_receive, 1.0);
    }

    #[test]
    fn handshake_labels_match_python() {
        let now = Local.timestamp_opt(1_700_000_100, 0).single().unwrap();
        let handshake = format_handshake(now, 1_700_000_000);
        assert_eq!(handshake.label, "0:01:40");
        assert_eq!(handshake.status, "running");
        assert_eq!(format_handshake(now, 0).label, "No Handshake");
    }
}
