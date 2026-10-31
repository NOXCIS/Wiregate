// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use serde_json::Value;

pub fn format_bytes(bytes: f64) -> String {
    if !bytes.is_finite() || bytes <= 0.0 {
        return "0 B".to_string();
    }
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", units[unit])
    } else {
        format!("{value:.2} {}", units[unit])
    }
}

pub fn format_rate(bytes: f64) -> String {
    format!("{}/s", format_bytes(bytes))
}

pub fn format_number(value: f64, digits: usize) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    format!("{value:.digits$}")
}

pub fn format_uptime(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m {}s", seconds % 60)
    }
}

pub fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let mut output = value
        .chars()
        .take(max.saturating_sub(1))
        .collect::<String>();
    output.push('…');
    output
}

pub fn value_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(other) => other.to_string(),
    }
}

pub fn value_f64(value: Option<&Value>) -> f64 {
    value
        .and_then(|inner| {
            inner
                .as_f64()
                .or_else(|| inner.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0.0)
}

pub fn value_i64(value: Option<&Value>) -> i64 {
    value
        .and_then(|inner| {
            inner
                .as_i64()
                .or_else(|| inner.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0)
}

pub fn friendly_date(raw: &str) -> String {
    if raw.is_empty() || raw == "N/A" {
        return raw.to_string();
    }
    raw.replace('T', " ").trim_end_matches('Z').to_string()
}

pub fn peer_status(peer: &Value) -> String {
    let active = peer
        .get("status")
        .and_then(Value::as_str)
        .map(|status| status.eq_ignore_ascii_case("running"))
        .unwrap_or(false);
    let handshake = peer
        .get("latest_handshake")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if active || (!handshake.is_empty() && handshake != "N/A" && handshake != "0") {
        "running".to_string()
    } else {
        "stopped".to_string()
    }
}

pub fn human_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}
