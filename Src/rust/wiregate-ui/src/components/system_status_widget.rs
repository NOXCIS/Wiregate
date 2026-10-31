// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Compact host telemetry strip shown above the configuration list.

use dioxus::prelude::*;
use serde_json::Value;

use crate::api;
use crate::auth::use_api;
use crate::i18n::use_i18n;
use crate::live::use_live;
use crate::platform::sleep_ms;

#[component]
pub fn SystemStatusWidget() -> Element {
    let api = use_api();
    let live = use_live();
    let i18n = use_i18n();
    let mut fetched = use_signal(|| Option::<Value>::None);

    use_future(move || {
        let api = api.clone();
        async move {
            loop {
                if let Ok(envelope) = api.get(api::SYSTEM_STATUS).await {
                    if let Ok(value) = api::envelope(envelope) {
                        fetched.set(Some(value));
                    }
                }
                sleep_ms(5000).await;
            }
        }
    });

    let pushed = (live.system_status)();
    let data = pushed.or_else(|| (fetched)());

    let cpu = data
        .as_ref()
        .map(|value| api::f64_at(value, &["cpu", "cpu_percent"]));
    let per_cpu = data
        .as_ref()
        .and_then(|value| value.get("cpu"))
        .and_then(|cpu| cpu.get("cpu_percent_per_cpu"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|value| value.as_f64().unwrap_or(0.0))
        .collect::<Vec<_>>();
    let memory = data
        .as_ref()
        .map(|value| api::f64_at(value, &["memory", "virtual_memory", "percent"]));
    let swap = data
        .as_ref()
        .map(|value| api::f64_at(value, &["memory", "swap_memory", "percent"]));
    let disks = data
        .as_ref()
        .and_then(|value| value.get("disk"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let primary_disk = disks
        .values()
        .next()
        .map(|disk| api::f64_at(disk, &["percent"]));

    rsx! {
        div { class: "row text-body g-3 mb-5",
            div { class: "col-md-6 col-sm-12 col-xl-3",
                MetricHeading {
                    icon: "cpu-fill",
                    label: i18n.tr("CPU"),
                    value: cpu,
                }
                PercentBar { value: cpu.unwrap_or(0.0), class: "progress-bar" }
                div { class: "d-flex mt-2 gap-1",
                    for (index, value) in per_cpu.iter().enumerate() {
                        CoreSquare {
                            key: "{index}",
                            label: format!("Core #{}", index + 1),
                            percentage: *value,
                            align_end: (index + 1) as f64 > (per_cpu.len() as f64 / 2.0).round(),
                            green: false,
                            float_top: 40,
                        }
                    }
                }
            }
            div { class: "col-md-6 col-sm-12 col-xl-3",
                MetricHeading {
                    icon: "device-ssd-fill",
                    label: i18n.tr("Storage"),
                    value: primary_disk,
                }
                PercentBar {
                    value: primary_disk.unwrap_or(0.0),
                    class: "progress-bar bg-success",
                }
                div { class: "d-flex mt-2 gap-1",
                    for (index, (mount, disk)) in disks.iter().enumerate() {
                        CoreSquare {
                            key: "{mount}",
                            label: mount.clone(),
                            percentage: api::f64_at(disk, &["percent"]),
                            align_end: (index + 1) as f64 > (disks.len() as f64 / 2.0).round(),
                            green: true,
                            float_top: 25,
                        }
                    }
                }
            }
            div { class: "col-md-6 col-sm-12 col-xl-3",
                MetricHeading {
                    icon: "memory",
                    label: i18n.tr("Memory"),
                    value: memory,
                }
                PercentBar { value: memory.unwrap_or(0.0), class: "progress-bar bg-info" }
            }
            div { class: "col-md-6 col-sm-12 col-xl-3",
                MetricHeading {
                    icon: "memory",
                    label: i18n.tr("Swap Memory"),
                    value: swap,
                }
                PercentBar { value: swap.unwrap_or(0.0), class: "progress-bar bg-warning" }
            }
        }
    }
}

#[component]
fn MetricHeading(icon: String, label: String, value: Option<f64>) -> Element {
    rsx! {
        div { class: "d-flex align-items-center",
            h6 { class: "text-muted",
                i { class: "bi bi-{icon} me-2" }
                "{label}"
            }
            h6 { class: "ms-auto",
                if let Some(value) = value {
                    "{value:.1}%"
                } else {
                    span { class: "spinner-border spinner-border-sm" }
                }
            }
        }
    }
}

#[component]
fn PercentBar(value: f64, class: String) -> Element {
    let width = value.clamp(0.0, 100.0);
    rsx! {
        div { class: "progress", role: "progressbar", style: "height: 6px",
            div { class: "{class}", style: "width: {width:.1}%" }
        }
    }
}

#[component]
fn CoreSquare(
    label: String,
    percentage: f64,
    align_end: bool,
    green: bool,
    float_top: i32,
) -> Element {
    let mut show = use_signal(|| false);
    let color = if green { "25 135 84" } else { "13 110 253" };
    let opacity = if green {
        percentage.clamp(0.0, 100.0)
    } else {
        (percentage * 10.0).clamp(0.0, 100.0)
    };
    let align = if align_end { "end-0" } else { "start-0" };
    rsx! {
        div {
            class: "flex-grow-1 square rounded-3 border position-relative",
            style: "height: 25px; background-color: rgb({color} / {opacity:.1}%);",
            onmouseenter: move |_| show.set(true),
            onmouseleave: move |_| show.set(false),
            if show() {
                div {
                    class: "floatingLabel z-3 border position-absolute d-block p-1 px-2 bg-body text-body rounded-3 border shadow d-flex {align}",
                    style: "top: {float_top}px; white-space: nowrap;",
                    small { class: "text-muted me-2", "{label}" }
                    small { class: "fw-bold", "{percentage:.1}%" }
                }
            }
        }
    }
}
