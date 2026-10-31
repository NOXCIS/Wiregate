// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Bootstrap Icons adapter.
//!
//! The old custom SVG icon set is gone; every call site now renders the same
//! `<i class="bi bi-...">` markup as the original Vue dashboard. Keeping the
//! name mapping here means pages only ever think in semantic names.

use dioxus::prelude::*;

fn bootstrap_icon(name: &str) -> &'static str {
    match name {
        "activity" | "chart" => "activity",
        "alert-triangle" | "warning" => "exclamation-triangle",
        "arrow-left" => "arrow-left",
        "arrow-right" => "arrow-right",
        "arrow-clockwise" | "refresh" => "arrow-clockwise",
        "arrow-repeat" => "arrow-repeat",
        "bolt" => "lightning-charge",
        "box-arrow-left" | "logout" => "box-arrow-left",
        "broadcast" | "ping" => "broadcast",
        "check" | "check-circle" => "check-circle",
        "chevron" | "chevron-right" => "chevron-right",
        "chevron-down" => "chevron-down",
        "circle" => "circle",
        "clock-history" => "clock-history",
        "clipboard" => "clipboard",
        "close" | "x" | "x-lg" => "x-lg",
        "cloud" => "cloud",
        "cloud-upload" => "cloud-upload",
        "cloud-arrow-up" | "upload" => "cloud-arrow-up",
        "cloud-arrow-down" | "download" => "cloud-arrow-down",
        "copy" => "clipboard",
        "cpu" => "cpu",
        "dashboard" | "grid" | "house" => "house",
        "database" => "database",
        "diagram-2" | "route" => "diagram-2",
        "diagram-3" | "mesh" => "diagram-3",
        "edit" | "pencil" => "pencil-square",
        "ethernet" | "tcp" => "ethernet",
        "external" => "box-arrow-up-right",
        "eye" => "eye",
        "eye-off" => "eye-slash",
        "file" => "file-earmark-text",
        "filter" => "funnel",
        "gear" | "settings" | "sliders" => "gear",
        "github" => "github",
        "globe" => "globe",
        "hard-drive" | "storage" => "hdd",
        "help" => "question-circle",
        "hdd-rack" => "hdd-rack",
        "inbox" => "inbox",
        "info" => "info-circle",
        "journal-text" | "changelog" => "journal-text",
        "key" => "key",
        "language" => "translate",
        "link" => "link-45deg",
        "list" => "list",
        "lock" => "lock",
        "mail" => "envelope",
        "maximize" => "arrows-fullscreen",
        "menu" => "list",
        "minimize" => "fullscreen-exit",
        "monitor" => "display",
        "moon" => "moon",
        "network" => "diagram-3",
        "pause" => "pause",
        "peers" | "users" | "person" => "people",
        "play" => "play",
        "plus" => "plus-lg",
        "plus-circle" => "plus-circle",
        "power" => "power",
        "qr" => "qr-code",
        "restore" => "arrow-counterclockwise",
        "save" => "floppy",
        "search" => "search",
        "server" => "server",
        "shield" => "shield",
        "shield-check" => "shield-check",
        "shuffle" => "shuffle",
        "sparkles" => "stars",
        "speedometer" => "speedometer2",
        "sun" => "sun",
        "terminal" => "terminal",
        "three-dots" | "three-dots-vertical" => "three-dots-vertical",
        "tools" | "wrench" => "tools",
        "trash" => "trash",
        "wifi" => "wifi",
        _ => "circle",
    }
}

#[component]
pub fn Icon(
    name: String,
    #[props(default = 20)] size: i32,
    #[props(default = "".to_string())] class: String,
) -> Element {
    let icon = bootstrap_icon(&name);
    let class = if name == "tor" {
        format!("tor-logo {class}")
    } else {
        format!("bi bi-{icon} {class}")
    };
    rsx! {
        i {
            class: "{class}",
            style: if size > 0 { "font-size: {size}px;" } else { "" },
            aria_hidden: "true",
        }
    }
}
