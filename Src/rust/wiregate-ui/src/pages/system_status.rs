// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Host telemetry: CPU, memory, disks, interfaces and top processes.

use dioxus::prelude::*;
use serde_json::Value;

use crate::api;
use crate::auth::use_api;
use crate::components::{LineSeries, Spinner, SvgLineChart};
use crate::i18n::use_i18n;
use crate::platform::sleep_ms;

fn push_history(signal: &mut Signal<Vec<f64>>, value: f64) {
    let mut values = signal.write();
    values.push(value);
    if values.len() > 30 {
        let overflow = values.len() - 30;
        values.drain(0..overflow);
    }
}

fn gigabytes(bytes: f64) -> String {
    format!("{:.4}", bytes / 1_024_000_000.0)
}

#[component]
pub fn SystemStatusPage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let status = use_signal(|| Value::Null);
    let loading = use_signal(|| true);
    let error = use_signal(|| Option::<String>::None);
    let cpu_history = use_signal(Vec::<f64>::new);
    let memory_history = use_signal(Vec::<f64>::new);
    let swap_history = use_signal(Vec::<f64>::new);
    let network_recv_history = use_signal(Vec::<f64>::new);
    let network_sent_history = use_signal(Vec::<f64>::new);
    let previous_network = use_signal(|| Option::<(f64, f64)>::None);

    use_future(move || {
        let api = api.clone();
        async move {
            let mut loading = loading;
            let mut status = status;
            let mut error = error;
            let mut cpu_history = cpu_history;
            let mut memory_history = memory_history;
            let mut swap_history = swap_history;
            let mut network_recv_history = network_recv_history;
            let mut network_sent_history = network_sent_history;
            let mut previous_network = previous_network;
            loop {
                match api.get(api::SYSTEM_STATUS).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            let cpu = api::f64_at(&value, &["cpu", "cpu_percent"]);
                            let memory =
                                api::f64_at(&value, &["memory", "virtual_memory", "percent"]);
                            let swap = api::f64_at(&value, &["memory", "swap_memory", "percent"]);
                            let interfaces = value
                                .get("network")
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            let mut received = 0.0;
                            let mut sent = 0.0;
                            for traffic in interfaces.values() {
                                received += api::f64_at(traffic, &["byte_recv"]);
                                sent += api::f64_at(traffic, &["byte_sent"]);
                            }
                            push_history(&mut cpu_history, cpu);
                            push_history(&mut memory_history, memory);
                            push_history(&mut swap_history, swap);
                            if let Some((last_received, last_sent)) = previous_network() {
                                push_history(
                                    &mut network_recv_history,
                                    ((received - last_received) / 1_024_000.0).max(0.0),
                                );
                                push_history(
                                    &mut network_sent_history,
                                    ((sent - last_sent) / 1_024_000.0).max(0.0),
                                );
                            } else {
                                push_history(&mut network_recv_history, 0.0);
                                push_history(&mut network_sent_history, 0.0);
                            }
                            previous_network.set(Some((received, sent)));
                            status.set(value);
                            error.set(None);
                        }
                        Err(message) => error.set(Some(message)),
                    },
                    Err(api_error) => error.set(Some(api_error.message())),
                }
                loading.set(false);
                sleep_ms(3000).await;
            }
        }
    });

    let snapshot = (status)();
    let cpu = api::f64_at(&snapshot, &["cpu", "cpu_percent"]);
    let per_cpu = snapshot
        .get("cpu")
        .and_then(|cpu| cpu.get("cpu_percent_per_cpu"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|value| value.as_f64().unwrap_or(0.0))
        .collect::<Vec<_>>();
    let memory = snapshot
        .get("memory")
        .and_then(|memory| memory.get("virtual_memory"))
        .cloned()
        .unwrap_or(Value::Null);
    let swap = snapshot
        .get("memory")
        .and_then(|memory| memory.get("swap_memory"))
        .cloned()
        .unwrap_or(Value::Null);
    let memory_percent = api::f64_at(&memory, &["percent"]);
    let swap_percent = api::f64_at(&swap, &["percent"]);
    let disks = snapshot
        .get("disk")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let interfaces = snapshot
        .get("network")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let cpu_top = snapshot
        .get("process")
        .and_then(|process| process.get("cpu_top_10"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let memory_top = snapshot
        .get("process")
        .and_then(|process| process.get("memory_top_10"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let latest_received = network_recv_history().last().copied().unwrap_or(0.0);
    let latest_sent = network_sent_history().last().copied().unwrap_or(0.0);
    let interface_count = interfaces.len();

    let cpu_series = vec![LineSeries::new(
        i18n.tr("CPU Usage"),
        "#0d6efd",
        cpu_history(),
    )];
    let memory_series = vec![
        LineSeries::new(i18n.tr("Memory Usage"), "#0dcaf0", memory_history()),
        LineSeries::new(i18n.tr("Swap Memory Usage"), "#ffc107", swap_history()),
    ];
    let network_series = vec![
        LineSeries::new(
            i18n.tr("Real Time Received Data Usage"),
            "#0dcaf0",
            network_recv_history(),
        ),
        LineSeries::new(
            i18n.tr("Real Time Sent Data Usage"),
            "#ffc107",
            network_sent_history(),
        ),
    ];

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-fluid px-lg-4",
                h3 { class: "mb-3 text-body", {i18n.tr("System Status")} }

                if *loading.read() {
                    Spinner { label: i18n.tr("Collecting metrics…") }
                } else if let Some(message) = (error)() {
                    div { class: "alert alert-danger", "{message}" }
                } else if snapshot.is_null() {
                    div { class: "alert alert-warning",
                        {i18n.tr("The server did not return a system snapshot.")}
                    }
                } else {
                    div { class: "row g-2 mb-2",
                        div { class: "col-sm-6",
                            div { class: "card rounded-3 h-100 shadow",
                                div { class: "card-body p-4",
                                    div { class: "d-flex flex-column gap-3",
                                        div { class: "d-flex flex-column gap-3", style: "height: 130px;",
                                            div { class: "d-flex align-items-center",
                                                h3 { class: "text-muted mb-0",
                                                    i { class: "bi bi-cpu-fill me-2" }
                                                    {i18n.tr("CPU")}
                                                }
                                                h3 { class: "ms-auto mb-0", "{cpu:.1}%" }
                                            }
                                            div { class: "progress", role: "progressbar", style: "height: 10px;",
                                                div {
                                                    class: "progress-bar",
                                                    style: "width: {cpu}%;",
                                                }
                                            }
                                            div { class: "d-flex gap-1",
                                                for (index, value) in per_cpu.iter().enumerate() {
                                                    CpuCoreSquare {
                                                        key: "{index}",
                                                        core_number: index,
                                                        percentage: *value,
                                                        align: index + 1 > per_cpu.len().div_ceil(2),
                                                    }
                                                }
                                            }
                                        }
                                        SvgLineChart {
                                            series: cpu_series,
                                            height: 200,
                                            legend: true,
                                            unit: "%".to_string(),
                                        }
                                        div { class: "d-flex align-items-center",
                                            h5 { class: "mb-0", {i18n.tr("Processes")} }
                                            h6 { class: "mb-0 ms-auto text-muted",
                                                small { {i18n.tr("CPU Usage")} }
                                            }
                                        }
                                        hr { class: "my-1" }
                                        div { class: "position-relative",
                                            if cpu_top.is_empty() {
                                                small { class: "text-muted",
                                                    {i18n.tr("No process data.")}
                                                }
                                            } else {
                                                for process in cpu_top.iter() {
                                                    ProcessRow {
                                                        key: "{api::string_at(process, &[\"pid\"])}",
                                                        process: process.clone(),
                                                        memory: false,
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "col-sm-6",
                            div { class: "card rounded-3 h-100 shadow",
                                div { class: "card-body p-4",
                                    div { class: "d-flex flex-column gap-3",
                                        div { class: "d-flex flex-column gap-3", style: "height: 130px;",
                                            div { class: "d-flex align-items-center",
                                                h3 { class: "text-muted",
                                                    i { class: "bi bi-memory me-2" }
                                                    {i18n.tr("Memory")}
                                                }
                                                h3 { class: "ms-auto", "{memory_percent:.1}%" }
                                            }
                                            div { class: "progress", role: "progressbar", style: "height: 10px;",
                                                div {
                                                    class: "progress-bar bg-info",
                                                    style: "width: {memory_percent}%;",
                                                }
                                            }
                                            div { class: "d-flex align-items-center",
                                                h6 { class: "mb-0", {i18n.tr("Swap Memory")} }
                                                h6 { class: "mb-0 ms-auto", "{swap_percent:.1}%" }
                                            }
                                            div { class: "progress", role: "progressbar", style: "height: 10px;",
                                                div {
                                                    class: "progress-bar bg-info-subtle",
                                                    style: "width: {swap_percent}%;",
                                                }
                                            }
                                        }
                                        SvgLineChart {
                                            series: memory_series,
                                            height: 200,
                                            legend: true,
                                            unit: "%".to_string(),
                                        }
                                        div { class: "d-flex align-items-center",
                                            h5 { class: "mb-0", {i18n.tr("Processes")} }
                                            h6 { class: "mb-0 ms-auto text-muted",
                                                small { {i18n.tr("Memory Usage")} }
                                            }
                                        }
                                        hr { class: "my-1" }
                                        div { class: "position-relative",
                                            if memory_top.is_empty() {
                                                small { class: "text-muted",
                                                    {i18n.tr("No process data.")}
                                                }
                                            } else {
                                                for process in memory_top.iter() {
                                                    ProcessRow {
                                                        key: "{api::string_at(process, &[\"pid\"])}",
                                                        process: process.clone(),
                                                        memory: true,
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "col-sm-12",
                            div { class: "card rounded-3 h-100 shadow",
                                div { class: "card-body p-4 d-flex gap-3 flex-column",
                                    div { class: "d-flex align-items-center gap-3",
                                        h3 { class: "text-muted mb-0",
                                            i { class: "bi bi-ethernet me-2" }
                                            {i18n.tr("Network")}
                                        }
                                        h3 { class: "ms-auto mb-0",
                                            if interface_count == 1 {
                                                {i18n.tr("1 Interface")}
                                            } else {
                                                {format!("{} {}", interface_count, i18n.tr("Interfaces"))}
                                            }
                                        }
                                    }
                                    div {
                                        h5 { class: "mb-0 text-end",
                                            span { class: "text-info",
                                                i { class: "bi bi-arrow-down" }
                                                " {latest_received:.2} MB/s"
                                            }
                                            span { class: "text-warning ms-2",
                                                i { class: "bi bi-arrow-up" }
                                                " {latest_sent:.2} MB/s"
                                            }
                                        }
                                    }
                                    SvgLineChart {
                                        series: network_series,
                                        height: 300,
                                        legend: true,
                                        unit: "MB/s".to_string(),
                                    }
                                    div { class: "row g-3",
                                        for (name , traffic) in interfaces.iter() {
                                            div { key: "{name}", class: "col-sm-6 fadeIn",
                                                div { class: "d-flex mb-2",
                                                    h6 { class: "mb-0", samp { "{name}" } }
                                                    h6 { class: "mb-0 ms-auto d-flex gap-2",
                                                        span { class: "text-info",
                                                            i { class: "bi bi-arrow-down" }
                                                            " {gigabytes(api::f64_at(traffic, &[\"byte_recv\"]))} GB"
                                                        }
                                                        span { class: "text-warning",
                                                            i { class: "bi bi-arrow-up" }
                                                            " {gigabytes(api::f64_at(traffic, &[\"byte_sent\"]))} GB"
                                                        }
                                                    }
                                                }
                                                {
                                                    let received = api::f64_at(traffic, &["byte_recv"]);
                                                    let sent = api::f64_at(traffic, &["byte_sent"]);
                                                    let total = received + sent;
                                                    let received_width = if total > 0.0 { received / total * 100.0 } else { 0.0 };
                                                    let sent_width = if total > 0.0 { sent / total * 100.0 } else { 0.0 };
                                                    rsx! {
                                                        div { class: "progress", role: "progressbar", style: "height: 10px;",
                                                            if received > 0.0 {
                                                                div {
                                                                    class: "progress-bar bg-info",
                                                                    style: "width: {received_width}%;",
                                                                }
                                                            }
                                                            if sent > 0.0 {
                                                                div {
                                                                    class: "progress-bar bg-warning",
                                                                    style: "width: {sent_width}%;",
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "col-sm-12",
                            div { class: "card rounded-3 h-100 shadow",
                                div { class: "card-body p-4 d-flex gap-3 flex-column",
                                    div { class: "d-flex align-items-center",
                                        h3 { class: "text-muted mb-0",
                                            i { class: "bi bi-device-ssd-fill me-2" }
                                            {i18n.tr("Storage")}
                                        }
                                        h3 { class: "ms-auto mb-0",
                                            if disks.len() == 1 {
                                                {i18n.tr("1 Partition")}
                                            } else {
                                                {format!("{} {}", disks.len(), i18n.tr("Partitions"))}
                                            }
                                        }
                                    }
                                    div { class: "row g-3",
                                        if disks.is_empty() {
                                            div { class: "col-12",
                                                small { class: "text-muted",
                                                    {i18n.tr("No mounted disks reported.")}
                                                }
                                            }
                                        }
                                        for (mount , disk) in disks.iter() {
                                            div { key: "{mount}", class: "col-sm-6 fadeIn",
                                                div { class: "d-flex mb-2",
                                                    h6 { class: "mb-0", samp { "{mount}" } }
                                                    h6 { class: "mb-0 ms-auto d-flex gap-2",
                                                        span { class: "text-success",
                                                            {
                                                                let used = api::f64_at(disk, &["used"]) / 1_024_000_000.0;
                                                                let total = api::f64_at(disk, &["total"]) / 1_024_000_000.0;
                                                                format!("{used:.2} / {total:.2} GB Used")
                                                            }
                                                        }
                                                    }
                                                }
                                                {
                                                    let percent = api::f64_at(disk, &["percent"]);
                                                    rsx! {
                                                        div { class: "progress", role: "progressbar", style: "height: 20px;",
                                                            div {
                                                                class: "progress-bar bg-success",
                                                                style: "width: {percent}%;",
                                                                "{percent:.0}%"
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CpuCoreSquare(core_number: usize, percentage: f64, align: bool) -> Element {
    let mut hovered = use_signal(|| false);
    let alpha = (percentage * 10.0).clamp(0.0, 100.0) / 100.0;
    rsx! {
        div {
            class: "flex-grow-1 square rounded-3 border position-relative p-2",
            style: "height: 40px; background-color: rgb(13 110 253 / {alpha});",
            onmouseenter: move |_| hovered.set(true),
            onmouseleave: move |_| hovered.set(false),
            if *hovered.read() {
                div {
                    class: if align {
                        "floatingLabel z-3 border position-absolute d-block p-1 px-2 bg-body text-body rounded-3 border shadow d-flex end-0"
                    } else {
                        "floatingLabel z-3 border position-absolute d-block p-1 px-2 bg-body text-body rounded-3 border shadow d-flex start-0"
                    },
                    style: "white-space: nowrap;",
                    small { class: "text-muted me-2", "Core #{core_number + 1}" }
                    small { class: "fw-bold", "{percentage:.0}%" }
                }
            }
        }
    }
}

#[component]
fn ProcessRow(process: Value, memory: bool) -> Element {
    let percentage = if memory {
        api::f64_at(&process, &["memory_percent"])
    } else {
        api::f64_at(&process, &["cpu_percent"])
    };
    let command = api::string_at(&process, &["command"]);
    let title = if command.is_empty() {
        api::string_at(&process, &["name"])
    } else {
        command
    };
    rsx! {
        div { class: "mb-1 d-flex gap-5",
            small { class: "process-title",
                i { class: "bi bi-code-square me-2" }
                samp { "{title}" }
            }
            small { class: "ms-auto process-percent", "{percentage:.1}%" }
        }
    }
}
