// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Real-time per-interface traffic rates derived from `wg/awg show transfer`.
//!
//! Mirrors `modules/core/TrafficMonitor.py`. State is intentionally
//! process-local: the first sample after startup (or an interface restart)
//! reports zero until a baseline exists.

use std::collections::HashMap;
use std::time::Instant;

use serde::Serialize;
use wiregate_domain::config_file::Protocol;

use crate::wg::{WgBackend, WgVariant};

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct TrafficRate {
    pub sent: f64,
    pub recv: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrafficSnapshot {
    pub sent: f64,
    pub recv: f64,
    pub sample_period: f64,
}

#[derive(Debug, Clone)]
struct Measurement {
    peers: HashMap<String, (u64, u64)>,
    totals: (u64, u64),
    at: Instant,
}

#[derive(Default)]
pub struct TrafficRateMonitor {
    last: HashMap<String, Measurement>,
}

impl TrafficRateMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    fn variant(protocol: Protocol) -> WgVariant {
        match protocol {
            Protocol::AmneziaWg => WgVariant::Awg,
            Protocol::WireGuard => WgVariant::Wg,
        }
    }

    async fn measure(
        &self,
        wg: &WgBackend,
        interface: &str,
        protocol: Protocol,
    ) -> Option<Measurement> {
        let rows = wg
            .show_transfer(interface, Self::variant(protocol))
            .await
            .ok()?;
        let mut peers = HashMap::new();
        let mut total_sent = 0u64;
        let mut total_recv = 0u64;
        for (key, sent, recv) in rows {
            peers.insert(key, (sent, recv));
            total_sent = total_sent.saturating_add(sent);
            total_recv = total_recv.saturating_add(recv);
        }
        Some(Measurement {
            peers,
            totals: (total_sent, total_recv),
            at: Instant::now(),
        })
    }

    /// Calculate the interface rate in Mbit/s since the previous sample.
    pub async fn sample(
        &mut self,
        wg: &WgBackend,
        interface: &str,
        protocol: Protocol,
    ) -> TrafficSnapshot {
        let Some(current) = self.measure(wg, interface, protocol).await else {
            return TrafficSnapshot {
                sent: 0.0,
                recv: 0.0,
                sample_period: 0.0,
            };
        };
        let Some(previous) = self.last.insert(interface.to_string(), current.clone()) else {
            return TrafficSnapshot {
                sent: 0.0,
                recv: 0.0,
                sample_period: 0.0,
            };
        };
        let elapsed = current.at.duration_since(previous.at).as_secs_f64();
        if elapsed <= 0.0 {
            return TrafficSnapshot {
                sent: 0.0,
                recv: 0.0,
                sample_period: 0.0,
            };
        }
        let sent_delta = if current.totals.0 >= previous.totals.0 {
            current.totals.0 - previous.totals.0
        } else {
            current.totals.0
        };
        let recv_delta = if current.totals.1 >= previous.totals.1 {
            current.totals.1 - previous.totals.1
        } else {
            current.totals.1
        };
        TrafficSnapshot {
            sent: round3((sent_delta as f64 * 8.0) / (elapsed * 1_000_000.0)),
            recv: round3((recv_delta as f64 * 8.0) / (elapsed * 1_000_000.0)),
            sample_period: round3(elapsed),
        }
    }

    /// Per-peer rates in Mbit/s. Returns an empty map until two samples exist.
    pub async fn peer_rates(
        &mut self,
        wg: &WgBackend,
        interface: &str,
        protocol: Protocol,
    ) -> HashMap<String, TrafficRate> {
        let Some(current) = self.measure(wg, interface, protocol).await else {
            return HashMap::new();
        };
        let previous = self.last.insert(interface.to_string(), current.clone());
        let Some(previous) = previous else {
            return HashMap::new();
        };
        let elapsed = current.at.duration_since(previous.at).as_secs_f64();
        if elapsed <= 0.0 {
            return HashMap::new();
        }
        let mut rates = HashMap::new();
        for (key, (sent, recv)) in current.peers.iter() {
            let Some((last_sent, last_recv)) = previous.peers.get(key) else {
                continue;
            };
            let sent_delta = if sent >= last_sent {
                sent - last_sent
            } else {
                *sent
            };
            let recv_delta = if recv >= last_recv {
                recv - last_recv
            } else {
                *recv
            };
            rates.insert(
                key.clone(),
                TrafficRate {
                    sent: round3((sent_delta as f64 * 8.0) / (elapsed * 1_000_000.0)),
                    recv: round3((recv_delta as f64 * 8.0) / (elapsed * 1_000_000.0)),
                },
            );
        }
        rates
    }
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_millibit_precise() {
        assert_eq!(round3(1.23456), 1.235);
        assert_eq!(TrafficRate::default().sent, 0.0);
    }
}
