// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

mod chart;
mod controls;
mod icon;
mod matrix_rain;
mod modal;
mod qr;
mod system_status_widget;
mod toast_center;

pub use chart::*;
pub use controls::*;
pub use icon::*;
pub use matrix_rain::*;
pub use modal::*;
pub use qr::*;
pub use system_status_widget::*;
pub use toast_center::*;

use dioxus::prelude::*;

#[component]
pub fn Spinner(#[props(default = "".to_string())] label: String) -> Element {
    rsx! {
        div { class: "d-flex align-items-center gap-2",
            div { class: "spinner-border spinner-border-sm", role: "status",
                span { class: "visually-hidden", "Loading" }
            }
            if !label.is_empty() {
                span { class: "text-muted", "{label}" }
            }
        }
    }
}

#[component]
pub fn EmptyState(
    title: String,
    #[props(default = "".to_string())] message: String,
    #[props(default = "".to_string())] icon: String,
) -> Element {
    rsx! {
        div { class: "text-center py-5",
            div { class: "text-body-secondary mb-3",
                Icon {
                    name: if icon.is_empty() { "inbox".to_string() } else { icon },
                    size: 48,
                }
            }
            h4 { class: "mb-2", "{title}" }
            if !message.is_empty() {
                p { class: "text-muted mb-0", "{message}" }
            }
        }
    }
}

#[component]
pub fn PageHeader(
    title: String,
    #[props(default = "".to_string())] subtitle: String,
    children: Element,
) -> Element {
    rsx! {
        div { class: "d-flex flex-wrap align-items-center justify-content-between gap-3 mb-3",
            div {
                h1 { class: "h3 mb-0 fw-bold", "{title}" }
                if !subtitle.is_empty() {
                    p { class: "text-muted mb-0 mt-1", "{subtitle}" }
                }
            }
            div { class: "d-flex flex-wrap align-items-center gap-2", {children} }
        }
    }
}

#[component]
pub fn StatusPill(
    #[props(default = false)] active: bool,
    #[props(default = "".to_string())] label: String,
) -> Element {
    rsx! {
        span { class: "d-inline-flex align-items-center gap-2",
            span { class: if active { "dot active" } else { "dot" } }
            if !label.is_empty() {
                "{label}"
            }
        }
    }
}

#[component]
pub fn ProtocolBadge(
    protocol: String,
    #[props(default = false)] has_tor: bool,
    #[props(default = false)] mini: bool,
) -> Element {
    let protocol = protocol.to_ascii_lowercase();
    let wg = protocol == "wg" || protocol == "wireguard";
    let awg = protocol == "awg" || protocol == "amneziawg";
    rsx! {
        div { class: "d-flex gap-1 align-items-center",
            if wg {
                span { class: "badge wireguardBg rounded-3 shadow",
                    "WireGuard "
                    if !mini { "Configuration" }
                }
            } else if awg {
                span { class: "badge amneziawgBg rounded-3 shadow",
                    "AmneziaWG "
                    if !mini { "Configuration" }
                }
            }
            if has_tor {
                span { class: "badge torBg rounded-3 shadow",
                    "Tor "
                    if !mini { "Proxy" }
                }
            }
        }
    }
}

#[component]
pub fn ProgressBar(value: f64, #[props(default = 100.0)] max: f64) -> Element {
    let width = if max > 0.0 {
        (value / max * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    rsx! {
        div { class: "progress",
            div {
                class: "progress-bar",
                role: "progressbar",
                style: "width: {width:.1}%",
                aria_valuenow: "{width:.1}",
                aria_valuemin: "0",
                aria_valuemax: "100",
            }
        }
    }
}
