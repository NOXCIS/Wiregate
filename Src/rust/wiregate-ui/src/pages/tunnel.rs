// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! TCP tunnel and Cloudflare tunnel controls.

use std::sync::Arc;

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_client::ApiClient;
use wiregate_types::ConfigurationDto;

use crate::api;
use crate::auth::use_api;
use crate::components::{Modal, TextField};
use crate::i18n::use_i18n;
use crate::platform::sleep_ms;
use crate::toast::use_toasts;

fn transport_kind(route: &Value) -> u8 {
    let tls = api::bool_at(route, &["use_tls"]);
    let websocket = api::bool_at(route, &["use_websocket"]);
    match (tls, websocket) {
        (true, true) => 3,
        (true, false) => 2,
        (false, true) => 1,
        (false, false) => 0,
    }
}

fn transport_info(kind: u8) -> (&'static str, &'static str, &'static str) {
    match kind {
        3 => (
            "bg-success-subtle text-success-emphasis",
            "bi-shield-check",
            "WSS",
        ),
        2 => (
            "bg-warning-subtle text-warning-emphasis",
            "bi-shield-lock",
            "TLS",
        ),
        1 => ("bg-info-subtle text-info-emphasis", "bi-globe", "WS"),
        _ => (
            "bg-secondary-subtle text-secondary-emphasis",
            "bi-ethernet",
            "TCP",
        ),
    }
}

#[component]
pub fn TunnelPage() -> Element {
    let i18n = use_i18n();
    let mut tab = use_signal(|| "tcp".to_string());
    let configurations = use_signal(Vec::<ConfigurationDto>::new);
    let loading = use_signal(|| true);
    let api = use_api();
    let current = (tab)();

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut configurations = configurations;
            let mut loading = loading;
            if let Ok(envelope) = api.get(api::CONFIGURATIONS).await {
                if let Ok(value) = api::envelope(envelope) {
                    if let Ok(items) = serde_json::from_value::<Vec<ConfigurationDto>>(value) {
                        configurations.set(items);
                    }
                }
            }
            loading.set(false);
        }
    });

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-fluid px-lg-4",
                div { class: "d-flex align-items-center justify-content-between mb-3",
                    h3 { class: "mb-0 text-body",
                        if current == "tcp" {
                            {i18n.tr("TCP Tunnel Server")}
                        } else {
                            {i18n.tr("Cloudflare Tunnel")}
                        }
                    }
                    div { class: "btn-group",
                        button {
                            class: if current == "tcp" { "btn btn-dark" } else { "btn btn-outline-secondary" },
                            r#type: "button",
                            onclick: move |_| tab.set("tcp".to_string()),
                            {i18n.tr("TCP Tunnel")}
                        }
                        button {
                            class: if current == "cloudflare" { "btn btn-dark" } else { "btn btn-outline-secondary" },
                            r#type: "button",
                            onclick: move |_| tab.set("cloudflare".to_string()),
                            {i18n.tr("Cloudflare")}
                        }
                    }
                }

                if *loading.read() {
                    div { class: "text-center py-5",
                        div { class: "spinner-border text-primary", role: "status",
                            span { class: "visually-hidden", "Loading..." }
                        }
                    }
                } else if current == "tcp" {
                    TcpSection { api: api.clone(), configurations: configurations() }
                } else {
                    CloudflareSection { api: api.clone(), configurations: configurations() }
                }
            }
        }
    }
}

#[component]
fn TcpSection(api: Arc<ApiClient>, configurations: Vec<ConfigurationDto>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut routes = use_signal(Vec::<Value>::new);
    let mut status = use_signal(|| Value::Null);
    let loading = use_signal(|| true);
    let mut target = use_signal(String::new);
    let mut tcp_port = use_signal(|| "443".to_string());
    let mut wg_port = use_signal(|| "51820".to_string());
    let mut max_connections = use_signal(|| "100".to_string());
    let mut max_queue_size = use_signal(|| "1000".to_string());
    let mut websocket = use_signal(|| false);
    let mut use_tls = use_signal(|| false);
    let mut use_standard_ssl = use_signal(|| true);
    let mut tls_cert_path = use_signal(String::new);
    let mut tls_key_path = use_signal(String::new);
    let mut tls_ca_path = use_signal(String::new);
    let busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut routes = routes;
            let mut status = status;
            let mut loading = loading;
            let mut error = error;
            loop {
                match api.get(api::TCP_TUNNEL_STATUS).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => status.set(value),
                        Err(message) => error.set(Some(message)),
                    },
                    Err(api_error) => error.set(Some(api_error.message())),
                }
                match api.get(api::TCP_TUNNEL_ROUTES).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => routes.set(api::arr(&value)),
                        Err(message) => error.set(Some(message)),
                    },
                    Err(api_error) => error.set(Some(api_error.message())),
                }
                loading.set(false);
                sleep_ms(10_000).await;
            }
        }
    });

    let reload = {
        let api = api.clone();
        EventHandler::new(move |_: ()| {
            let api = api.clone();
            spawn(async move {
                if let Ok(envelope) = api.get(api::TCP_TUNNEL_STATUS).await {
                    if let Ok(value) = api::envelope(envelope) {
                        status.set(value);
                    }
                }
                if let Ok(envelope) = api.get(api::TCP_TUNNEL_ROUTES).await {
                    if let Ok(value) = api::envelope(envelope) {
                        routes.set(api::arr(&value));
                    }
                }
            });
        })
    };

    let enable = {
        let api = api.clone();
        move |_| {
            let name = (target)();
            if name.is_empty() {
                error.set(Some(i18n.tr("Choose a configuration")));
                return;
            }
            let tcp = (tcp_port)().parse::<i64>().unwrap_or(443);
            if !(1..=65535).contains(&tcp) {
                error.set(Some(i18n.tr("Please enter a valid TCP port (1-65535)")));
                return;
            }
            let api = api.clone();
            let body = json!({
                "tcp_port": tcp,
                "wireguard_port": (wg_port)().parse::<i64>().unwrap_or(51820),
                "max_connections": (max_connections)().parse::<i64>().unwrap_or(100),
                "max_queue_size": (max_queue_size)().parse::<i64>().unwrap_or(1000),
                "use_websocket": (websocket)(),
                "use_tls": (use_tls)(),
                "tls_cert_path": if (use_standard_ssl)() { Value::Null } else { Value::String((tls_cert_path)()) },
                "tls_key_path": if (use_standard_ssl)() { Value::Null } else { Value::String((tls_key_path)()) },
                "tls_ca_path": if (tls_ca_path)().is_empty() { Value::Null } else { Value::String((tls_ca_path)()) },
            });
            let path = api::tcp_tunnel_enable(&name);
            let mut busy = busy;
            let mut error = error;
            let mut routes = routes;
            let mut target = target;
            let mut tcp_port = tcp_port;
            let mut max_connections = max_connections;
            let mut max_queue_size = max_queue_size;
            let mut websocket = websocket;
            let mut use_tls = use_tls;
            let mut use_standard_ssl = use_standard_ssl;
            let mut tls_cert_path = tls_cert_path;
            let mut tls_key_path = tls_key_path;
            let mut tls_ca_path = tls_ca_path;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(&path, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            let updated = value.get("routes").cloned().unwrap_or(Value::Null);
                            if updated.is_array() {
                                routes.set(api::arr(&updated));
                            }
                            target.set(String::new());
                            tcp_port.set("443".to_string());
                            max_connections.set("100".to_string());
                            max_queue_size.set("1000".to_string());
                            websocket.set(false);
                            use_tls.set(false);
                            use_standard_ssl.set(true);
                            tls_cert_path.set(String::new());
                            tls_key_path.set(String::new());
                            tls_ca_path.set(String::new());
                            error.set(None);
                            toasts.success(i18n.tr("Route added"));
                        }
                        Err(message) => {
                            error.set(Some(message.clone()));
                            toasts.danger(message);
                        }
                    },
                    Err(api_error) => {
                        let message = api_error.message();
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                }
                busy.set(false);
            });
        }
    };

    let disable = {
        let api = api.clone();
        EventHandler::new(move |name: String| {
            let api = api.clone();
            let path = api::tcp_tunnel_disable(&name);
            let mut routes = routes;
            let toasts = toasts;
            spawn(async move {
                match api.post(&path, json!({})).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Route removed"));
                            if let Ok(envelope) = api.get(api::TCP_TUNNEL_ROUTES).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    routes.set(api::arr(&value));
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        })
    };

    let all_routes = (routes)();
    let available_configs = configurations
        .iter()
        .filter(|config| {
            !all_routes
                .iter()
                .any(|route| api::string_at(route, &["config_name"]) == config.name)
        })
        .cloned()
        .collect::<Vec<_>>();

    let mut grouped = std::collections::BTreeMap::<i64, Vec<Value>>::new();
    for route in all_routes.iter() {
        let port = api::f64_at(route, &["tcp_port"]) as i64;
        grouped.entry(port).or_default().push(route.clone());
    }

    let route_count = api::f64_at(&status(), &["route_count"]) as i64;
    let running_count = api::f64_at(&status(), &["running_count"]) as i64;
    let server_count = api::f64_at(&status(), &["count"]) as i64;

    rsx! {
        div { class: "row g-4 mb-4",
            div { class: "col-12 col-lg-8",
                div { class: "card border-0 shadow-sm rounded-4",
                    div { class: "card-body p-4",
                        div { class: "d-flex align-items-center justify-content-between mb-4 flex-wrap gap-2",
                            h5 { class: "mb-0 d-flex align-items-center gap-2",
                                i { class: "bi bi-hdd-network-fill" }
                                {i18n.tr("Server Status")}
                            }
                            div { class: "d-flex align-items-center gap-2 flex-wrap",
                                if running_count > 0 {
                                    span { class: "badge bg-success d-flex align-items-center gap-2 px-3 py-2",
                                        span { class: "pulse-dot bg-white" }
                                        "{running_count} "
                                        {i18n.tr("Running")}
                                    }
                                } else {
                                    span { class: "badge bg-secondary px-3 py-2",
                                        {i18n.tr("No Active Tunnels")}
                                    }
                                }
                                button {
                                    class: "btn btn-sm btn-outline-secondary",
                                    r#type: "button",
                                    disabled: *loading.read(),
                                    onclick: move |_| reload.call(()),
                                    i { class: "bi bi-arrow-clockwise" }
                                }
                            }
                        }
                        div { class: "row g-4",
                            div { class: "col-6 col-md-4",
                                div { class: "p-3 bg-body-tertiary rounded-3 text-center",
                                    div { class: "text-muted small mb-1", {i18n.tr("Configured Routes")} }
                                    div { class: "h4 mb-0 font-monospace text-primary", "{route_count}" }
                                }
                            }
                            div { class: "col-6 col-md-4",
                                div { class: "p-3 bg-body-tertiary rounded-3 text-center",
                                    div { class: "text-muted small mb-1", {i18n.tr("Active Servers")} }
                                    div { class: "h4 mb-0 font-monospace text-success", "{running_count}" }
                                }
                            }
                            div { class: "col-6 col-md-4",
                                div { class: "p-3 bg-body-tertiary rounded-3 text-center",
                                    div { class: "text-muted small mb-1", {i18n.tr("Total Servers")} }
                                    div { class: "h4 mb-0 font-monospace", "{server_count}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "col-12 col-lg-4",
                div { class: "card border-0 shadow-sm rounded-4 h-100 bg-body-tertiary",
                    div { class: "card-body p-4",
                        h6 { class: "mb-3 d-flex align-items-center gap-2",
                            i { class: "bi bi-info-circle-fill text-primary" }
                            {i18n.tr("How It Works")}
                        }
                        p { class: "small text-muted mb-3",
                            {i18n.tr("One tunnel server per TCP port. Multiple WireGuard configs can share the same port via routing.")}
                        }
                        h6 { class: "small text-muted mb-2", {i18n.tr("Transport Options:")} }
                        ul { class: "list-unstyled small mb-0",
                            li { class: "mb-2 d-flex align-items-start gap-2",
                                span { class: "badge bg-secondary-subtle text-secondary-emphasis", style: "min-width: 45px;", "TCP" }
                                span { class: "text-muted", {i18n.tr("Raw TCP transport")} }
                            }
                            li { class: "mb-2 d-flex align-items-start gap-2",
                                span { class: "badge bg-warning-subtle text-warning-emphasis", style: "min-width: 45px;", "TLS" }
                                span { class: "text-muted", {i18n.tr("Encrypted TCP with TLS/SSL")} }
                            }
                            li { class: "mb-2 d-flex align-items-start gap-2",
                                span { class: "badge bg-info-subtle text-info-emphasis", style: "min-width: 45px;", "WS" }
                                span { class: "text-muted", {i18n.tr("WebSocket for proxy compatibility")} }
                            }
                            li { class: "mb-2 d-flex align-items-start gap-2",
                                span { class: "badge bg-success-subtle text-success-emphasis", style: "min-width: 45px;", "WSS" }
                                span { class: "text-muted", {i18n.tr("WebSocket over TLS (most secure)")} }
                            }
                        }
                    }
                }
            }
        }

        div { class: "card border-0 shadow-sm rounded-4",
            div { class: "card-header bg-transparent border-0 p-4 pb-3",
                div { class: "d-flex align-items-center justify-content-between flex-wrap gap-2",
                    h5 { class: "mb-0 d-flex align-items-center gap-2 flex-wrap",
                        i { class: "bi bi-signpost-split" }
                        {i18n.tr("Configured Routes")}
                        if !all_routes.is_empty() {
                            span { class: "badge bg-primary-subtle text-primary-emphasis ms-2",
                                "{all_routes.len()} "
                                {i18n.tr("routes")}
                            }
                            span { class: "badge bg-secondary-subtle text-secondary-emphasis ms-1",
                                "{grouped.len()} "
                                {i18n.tr("servers")}
                            }
                        }
                    }
                    button {
                        class: "btn btn-sm btn-outline-secondary",
                        r#type: "button",
                        disabled: *loading.read(),
                        title: i18n.tr("Refresh"),
                        onclick: move |_| reload.call(()),
                        i { class: "bi bi-arrow-clockwise" }
                    }
                }
            }
            div { class: "card-body p-4",
                if let Some(message) = (error)() {
                    div { class: "alert alert-danger", "{message}" }
                }
                if all_routes.is_empty() {
                    div { class: "text-center py-5 text-muted",
                        i { class: "bi bi-signpost fs-1 mb-3 d-block opacity-50" }
                        p { class: "mb-0", {i18n.tr("No routes configured")} }
                        p { class: "small", {i18n.tr("Add a route below to get started")} }
                    }
                } else {
                    for (tcp_port_value, port_routes) in grouped.iter() {
                        div { key: "{tcp_port_value}", class: "mb-4",
                            div { class: "d-flex align-items-center gap-2 mb-2 pb-2 border-bottom flex-wrap",
                                i { class: "bi bi-hdd-stack text-primary" }
                                span { class: "fw-semibold", "TCP Port" }
                                code { class: "bg-primary-subtle text-primary-emphasis px-2 py-1 rounded fw-bold",
                                    "{tcp_port_value}"
                                }
                                {
                                    let kind = port_routes.iter().map(transport_kind).max().unwrap_or(0);
                                    let (class, icon, label) = transport_info(kind);
                                    rsx! {
                                        span { class: "badge {class}",
                                            i { class: "bi {icon} me-1" }
                                            "{label}"
                                        }
                                    }
                                }
                                if port_routes.len() > 1 {
                                    span { class: "badge bg-primary-subtle text-primary-emphasis",
                                        i { class: "bi bi-diagram-2 me-1" }
                                        "{port_routes.len()} routes sharing"
                                    }
                                }
                                if api::bool_at(&port_routes[0], &["running"]) {
                                    span { class: "badge bg-success-subtle text-success-emphasis ms-auto",
                                        i { class: "bi bi-check-circle me-1" }
                                        "Server Running"
                                    }
                                } else {
                                    span { class: "badge bg-secondary-subtle text-secondary-emphasis ms-auto",
                                        "Server Stopped"
                                    }
                                }
                            }
                            div { class: "table-responsive",
                                table { class: "table table-hover align-middle mb-0",
                                    thead { class: "table-light",
                                        tr {
                                            th { {i18n.tr("Configuration")} }
                                            th { {i18n.tr("WireGuard Port")} }
                                            th { {i18n.tr("Transport")} }
                                            th { class: "text-end", {i18n.tr("Actions")} }
                                        }
                                    }
                                    tbody {
                                        for route in port_routes.iter() {
                                            tr { key: "{api::string_at(route, &[\"config_name\"])}",
                                                td {
                                                    div { class: "d-flex align-items-center gap-2",
                                                        i { class: "bi bi-hdd-network text-muted" }
                                                        span { class: "fw-medium", {api::string_at(route, &["config_name"])} }
                                                    }
                                                }
                                                td {
                                                    code { class: "bg-body-tertiary px-2 py-1 rounded",
                                                        {format!("{}", api::f64_at(route, &["wireguard_port"]) as i64)}
                                                    }
                                                }
                                                td {
                                                    {
                                                        let (class, icon, label) = transport_info(transport_kind(route));
                                                        rsx! {
                                                            span { class: "badge {class}",
                                                                i { class: "bi {icon} me-1" }
                                                                "{label}"
                                                            }
                                                        }
                                                    }
                                                }
                                                td { class: "text-end",
                                                    button {
                                                        class: "btn btn-sm btn-outline-danger",
                                                        r#type: "button",
                                                        title: i18n.tr("Remove Route"),
                                                        onclick: {
                                                            let name = api::string_at(route, &["config_name"]);
                                                            move |_| disable.call(name.clone())
                                                        },
                                                        i { class: "bi bi-trash" }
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

        div { class: "card border-0 shadow-sm rounded-4 mt-4",
            div { class: "card-header bg-transparent border-0 p-4 pb-3",
                h5 { class: "mb-0 d-flex align-items-center gap-2",
                    i { class: "bi bi-plus-circle" }
                    {i18n.tr("Add New Route")}
                    if !available_configs.is_empty() {
                        span { class: "badge bg-success-subtle text-success-emphasis ms-2",
                            "{available_configs.len()} "
                            {i18n.tr("available")}
                        }
                    }
                }
            }
            div { class: "card-body p-4",
                div { class: "alert alert-info border-0 rounded-3 d-flex align-items-start gap-3 mb-4",
                    i { class: "bi bi-info-circle-fill fs-5 mt-1" }
                    div { class: "small",
                        strong { "Multiple routes can share a single TCP port." }
                        " When you add a route with the same TCP port as an existing route, they will share the same tunnel server. The server uses a routing protocol where clients identify their target WireGuard port at connection start."
                    }
                }

                div { class: "row g-3 mb-4",
                    div { class: "col-12 col-md-6",
                        label { class: "form-label small text-muted d-flex align-items-center gap-1",
                            i { class: "bi bi-hdd-network me-1" }
                            {i18n.tr("Configuration")}
                        }
                        select {
                            class: "form-select",
                            disabled: busy(),
                            value: (target)(),
                            onchange: move |event| {
                                let name = event.value();
                                target.set(name.clone());
                                if let Some(config) = configurations.iter().find(|config| config.name == name) {
                                    wg_port.set(config.listen_port.clone());
                                }
                            },
                            option { value: "", "Select a configuration..." }
                            for config in available_configs.iter() {
                                option {
                                    key: "{config.name}",
                                    value: "{config.name}",
                                    "{config.name} (Port {config.listen_port})"
                                }
                            }
                        }
                        div { class: "form-text", {i18n.tr("Choose which WireGuard configuration to add a TCP route for")} }
                    }
                }

                div { class: "row g-3 mb-4",
                    div { class: "col-12 col-md-6",
                        label { class: "form-label small text-muted d-flex align-items-center gap-1",
                            i { class: "bi bi-ethernet me-1" }
                            {i18n.tr("TCP Port")}
                        }
                        input {
                            r#type: "number",
                            class: "form-control font-monospace",
                            min: "1",
                            max: "65535",
                            value: (tcp_port)(),
                            disabled: busy(),
                            oninput: move |event| tcp_port.set(event.value()),
                        }
                        div { class: "form-text",
                            {i18n.tr("Port clients will connect to over TCP. Use an existing port to share the tunnel server.")}
                        }
                    }
                    div { class: "col-12 col-md-6",
                        label { class: "form-label small text-muted d-flex align-items-center gap-1",
                            i { class: "bi bi-hdd-network me-1" }
                            {i18n.tr("WireGuard Port")}
                            if !target().is_empty() {
                                span { class: "badge bg-success-subtle text-success-emphasis ms-2", "Auto-filled" }
                            }
                        }
                        input {
                            r#type: "number",
                            class: "form-control font-monospace",
                            min: "1",
                            max: "65535",
                            value: (wg_port)(),
                            readonly: true,
                        }
                        div { class: "form-text",
                            {i18n.tr("WireGuard's UDP listen port (auto-filled from selected configuration)")}
                        }
                    }
                }

                div { class: "row g-3 mb-4",
                    div { class: "col-12 col-md-6",
                        label { class: "form-label small text-muted d-flex align-items-center gap-1",
                            i { class: "bi bi-diagram-3 me-1" }
                            {i18n.tr("Max Connections")}
                        }
                        input {
                            r#type: "number",
                            class: "form-control font-monospace",
                            min: "1",
                            max: "10000",
                            value: (max_connections)(),
                            disabled: busy(),
                            oninput: move |event| max_connections.set(event.value()),
                        }
                        div { class: "form-text", {i18n.tr("Max concurrent TCP connections per UDP source (default: 100)")} }
                    }
                    div { class: "col-12 col-md-6",
                        label { class: "form-label small text-muted d-flex align-items-center gap-1",
                            i { class: "bi bi-stack me-1" }
                            {i18n.tr("Max Queue Size")}
                        }
                        input {
                            r#type: "number",
                            class: "form-control font-monospace",
                            min: "1",
                            max: "10000",
                            value: (max_queue_size)(),
                            disabled: busy(),
                            oninput: move |event| max_queue_size.set(event.value()),
                        }
                        div { class: "form-text", {i18n.tr("Max queued packets per connection (default: 1000)")} }
                    }
                }

                div { class: "row g-3 mb-4",
                    div { class: "col-12",
                        label { class: "form-label small text-muted mb-2",
                            i { class: "bi bi-arrow-left-right me-1" }
                            {i18n.tr("Transport Options")}
                        }
                        div { class: "d-flex flex-wrap gap-4",
                            div { class: "form-check form-switch",
                                input {
                                    class: "form-check-input",
                                    r#type: "checkbox",
                                    role: "switch",
                                    id: "newConfigUseWebSocket",
                                    checked: websocket(),
                                    disabled: busy(),
                                    onchange: move |_| websocket.set(!websocket()),
                                }
                                label { class: "form-check-label", r#for: "newConfigUseWebSocket",
                                    i { class: "bi bi-globe me-1" }
                                    {i18n.tr("WebSocket Transport")}
                                }
                                div { class: "form-text small mt-1",
                                    {i18n.tr("Wrap traffic in WebSocket frames for better firewall/proxy compatibility")}
                                }
                            }
                            div { class: "form-check form-switch",
                                input {
                                    class: "form-check-input",
                                    r#type: "checkbox",
                                    role: "switch",
                                    id: "newConfigUseTls",
                                    checked: use_tls(),
                                    disabled: busy(),
                                    onchange: move |_| use_tls.set(!use_tls()),
                                }
                                label { class: "form-check-label", r#for: "newConfigUseTls",
                                    i { class: "bi bi-shield-lock me-1" }
                                    {i18n.tr("TLS Encryption")}
                                }
                                div { class: "form-text small mt-1",
                                    {i18n.tr("Encrypt traffic using TLS/SSL. Auto-generates self-signed certificate if none provided. When combined with WebSocket, creates WSS.")}
                                }
                            }
                        }
                    }
                }

                if use_tls() {
                    div { class: "card bg-body-secondary border-0 rounded-3 p-4 mb-4",
                        h6 { class: "mb-3 d-flex align-items-center gap-2",
                            i { class: "bi bi-file-earmark-lock text-warning" }
                            {i18n.tr("TLS Certificate Settings")}
                            span { class: "badge bg-secondary-subtle text-secondary-emphasis ms-auto", "Optional" }
                        }
                        div { class: "mb-3",
                            div { class: "form-check form-switch",
                                input {
                                    class: "form-check-input",
                                    r#type: "checkbox",
                                    id: "useStandardSSL",
                                    checked: use_standard_ssl(),
                                    disabled: busy(),
                                    onchange: move |_| use_standard_ssl.set(!use_standard_ssl()),
                                }
                                label { class: "form-check-label", r#for: "useStandardSSL",
                                    strong { {i18n.tr("Use Standard SSL Certificate Locations")} }
                                }
                            }
                            if use_standard_ssl() {
                                div { class: "form-text ms-4 mt-2",
                                    {i18n.tr("Server will search standard locations for cert.pem and key.pem files in priority order:")}
                                    ul { class: "mb-0 mt-2 small",
                                        for location in ["/WireGate/SSL_CERT", "./SSL_CERT", "./configs/ssl", "/etc/ssl/wiregate"] {
                                            li { key: "{location}", class: "font-monospace",
                                                "{location}/cert.pem, {location}/key.pem"
                                            }
                                        }
                                    }
                                    div { class: "mt-2",
                                        {i18n.tr("If not found in standard locations, a self-signed certificate will be auto-generated.")}
                                    }
                                }
                            }
                        }
                        if !use_standard_ssl() {
                            div { class: "row g-3",
                                div { class: "col-12 col-md-6",
                                    label { class: "form-label small text-muted",
                                        i { class: "bi bi-file-earmark-lock me-1" }
                                        {i18n.tr("Certificate Path")}
                                        span { class: "text-muted ms-1", "(optional)" }
                                    }
                                    input {
                                        r#type: "text",
                                        class: "form-control font-monospace",
                                        placeholder: "Auto-generated if empty",
                                        value: (tls_cert_path)(),
                                        disabled: busy(),
                                        oninput: move |event| tls_cert_path.set(event.value()),
                                    }
                                }
                                div { class: "col-12 col-md-6",
                                    label { class: "form-label small text-muted",
                                        i { class: "bi bi-key me-1" }
                                        {i18n.tr("Private Key Path")}
                                        span { class: "text-muted ms-1", "(optional)" }
                                    }
                                    input {
                                        r#type: "text",
                                        class: "form-control font-monospace",
                                        placeholder: "Auto-generated if empty",
                                        value: (tls_key_path)(),
                                        disabled: busy(),
                                        oninput: move |event| tls_key_path.set(event.value()),
                                    }
                                }
                                div { class: "col-12",
                                    label { class: "form-label small text-muted",
                                        i { class: "bi bi-file-earmark-check me-1" }
                                        {i18n.tr("CA Certificate Path")}
                                        span { class: "text-muted ms-1", "(optional)" }
                                    }
                                    input {
                                        r#type: "text",
                                        class: "form-control font-monospace",
                                        placeholder: "/etc/ssl/certs/ca.crt",
                                        value: (tls_ca_path)(),
                                        disabled: busy(),
                                        oninput: move |event| tls_ca_path.set(event.value()),
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "d-flex justify-content-end pt-3 border-top",
                    button {
                        class: "btn btn-primary btn-lg px-4",
                        r#type: "button",
                        disabled: busy() || target().is_empty(),
                        onclick: enable,
                        if busy() {
                            span { class: "spinner-border spinner-border-sm me-2" }
                        } else {
                            i { class: "bi bi-plus-lg me-2" }
                        }
                        {i18n.tr("Add Route")}
                    }
                }
            }
        }
    }
}

#[component]
fn CloudflareSection(api: Arc<ApiClient>, configurations: Vec<ConfigurationDto>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut status = use_signal(|| Value::Null);
    let settings = use_signal(|| Value::Null);
    let mut account_id = use_signal(String::new);
    let mut zone = use_signal(String::new);
    let mut api_token = use_signal(String::new);
    let loading = use_signal(|| true);
    let busy = use_signal(|| false);
    let error = use_signal(|| Option::<String>::None);
    let mut enable_open = use_signal(|| false);
    let mut target = use_signal(String::new);
    let tcp_port = use_signal(|| "443".to_string());
    let mut hostname = use_signal(String::new);
    let tunnel_name = use_signal(|| "wiregate".to_string());
    let tunnel_token = use_signal(String::new);
    let mut managed = use_signal(|| "api".to_string());
    let enabling = use_signal(|| false);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut status = status;
            let mut settings = settings;
            let mut account_id = account_id;
            let mut zone = zone;
            let mut api_token = api_token;
            let mut loading = loading;
            let mut error = error;
            if let Ok(envelope) = api.get(api::CLOUDFLARE_STATUS).await {
                match api::envelope(envelope) {
                    Ok(value) => status.set(value),
                    Err(message) => error.set(Some(message)),
                }
            }
            if let Ok(envelope) = api.get(api::CLOUDFLARE_SETTINGS).await {
                if let Ok(value) = api::envelope(envelope) {
                    account_id.set(api::string_at(&value, &["account_id"]));
                    zone.set(api::string_at(&value, &["zone"]));
                    api_token.set(api::string_at(&value, &["api_token"]));
                    settings.set(value);
                }
            }
            loading.set(false);
        }
    });

    let reload = {
        let api = api.clone();
        move || {
            let api = api.clone();
            spawn(async move {
                if let Ok(envelope) = api.get(api::CLOUDFLARE_STATUS).await {
                    if let Ok(value) = api::envelope(envelope) {
                        status.set(value);
                    }
                }
            });
        }
    };

    let save = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = json!({
                "account_id": (account_id)(),
                "zone": (zone)(),
                "api_token": if (api_token)().is_empty() || (api_token)() == "***" { Value::Null } else { Value::String((api_token)()) },
            });
            let mut busy = busy;
            let mut error = error;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::CLOUDFLARE_SETTINGS, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            api_token.set(api::string_at(&value, &["api_token"]));
                            toasts.success(i18n.tr("Cloudflare settings saved"));
                        }
                        Err(message) => {
                            error.set(Some(message.clone()));
                            toasts.danger(message);
                        }
                    },
                    Err(api_error) => {
                        let message = api_error.message();
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                }
                busy.set(false);
            });
        }
    };

    let verify = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let toasts = toasts;
            spawn(async move {
                match api.post(api::CLOUDFLARE_VERIFY, json!({})).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => toasts.success(api::string_at(&value, &["message"])),
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        }
    };

    let open_enable = {
        let configurations = configurations.clone();
        let zone_value = (zone)();
        move |_| {
            if target().is_empty() {
                if let Some(first) = configurations.first() {
                    target.set(first.name.clone());
                    if !zone_value.is_empty() {
                        hostname.set(format!("{}.{zone_value}", first.name));
                    }
                }
            }
            enable_open.set(true);
        }
    };

    let enable = {
        let api = api.clone();
        move |_| {
            let name = (target)();
            if name.is_empty() {
                return;
            }
            let api = api.clone();
            let body = json!({
                "tcp_port": (tcp_port)().parse::<i64>().unwrap_or(443),
                "hostname": (hostname)(),
                "tunnel_name": (tunnel_name)(),
                "managed": (managed)(),
                "tunnel_token": (tunnel_token)(),
            });
            let path = api::cloudflare_enable(&name);
            let mut enabling = enabling;
            let toasts = toasts;
            enabling.set(true);
            spawn(async move {
                match api.post(&path, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            enable_open.set(false);
                            toasts.success(i18n.tr("Cloudflare tunnel enabled"));
                            if let Ok(envelope) = api.get(api::CLOUDFLARE_STATUS).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    status.set(value);
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                enabling.set(false);
            });
        }
    };

    let disable = {
        let api = api.clone();
        EventHandler::new(move |name: String| {
            let api = api.clone();
            let path = api::cloudflare_disable(&name);
            let toasts = toasts;
            spawn(async move {
                match api.post(&path, json!({})).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Cloudflare tunnel disabled"));
                            if let Ok(envelope) = api.get(api::CLOUDFLARE_STATUS).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    status.set(value);
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        })
    };

    let routes = api::arr(&status().get("routes").cloned().unwrap_or(Value::Null));
    let cloudflared_running = api::bool_at(&status(), &["cloudflared", "running"]);
    let options = configurations
        .iter()
        .map(|config| (config.name.clone(), config.name.clone()))
        .collect::<Vec<_>>();

    rsx! {
        if *loading.read() {
            div { class: "text-center py-5",
                div { class: "spinner-border text-primary", role: "status",
                    span { class: "visually-hidden", "Loading..." }
                }
            }
        } else {
            div { class: "row g-4",
                div { class: "col-12 col-lg-5",
                    div { class: "card border-0 shadow-sm rounded-4 h-100",
                        div { class: "card-body p-4",
                            div { class: "d-flex align-items-center justify-content-between mb-3",
                                h5 { class: "mb-0 d-flex align-items-center gap-2",
                                    i { class: "bi bi-cloud-fill" }
                                    {i18n.tr("Cloudflare API")}
                                }
                                if cloudflared_running {
                                    span { class: "badge bg-success",
                                        i { class: "bi bi-check-circle me-1" }
                                        {i18n.tr("cloudflared running")}
                                    }
                                } else {
                                    span { class: "badge bg-secondary", {i18n.tr("cloudflared stopped")} }
                                }
                            }
                            if let Some(message) = (error)() {
                                div { class: "alert alert-danger", "{message}" }
                            }
                            div { class: "mb-3",
                                label { class: "form-label small text-muted", {i18n.tr("Account ID")} }
                                input {
                                    class: "form-control font-monospace",
                                    value: (account_id)(),
                                    oninput: move |event| account_id.set(event.value()),
                                }
                            }
                            div { class: "mb-3",
                                label { class: "form-label small text-muted", {i18n.tr("Zone")} }
                                input {
                                    class: "form-control font-monospace",
                                    placeholder: "example.com",
                                    value: (zone)(),
                                    oninput: move |event| zone.set(event.value()),
                                }
                            }
                            div { class: "mb-3",
                                label { class: "form-label small text-muted", {i18n.tr("API token")} }
                                input {
                                    r#type: "password",
                                    class: "form-control font-monospace",
                                    value: (api_token)(),
                                    oninput: move |event| api_token.set(event.value()),
                                }
                                div { class: "form-text", {i18n.tr("Leave as *** to keep the stored token.")} }
                                if api::bool_at(&settings(), &["api_token_from_env"]) {
                                    div { class: "form-text", {i18n.tr("A token is supplied through CF_API_TOKEN.")} }
                                }
                            }
                            div { class: "d-flex justify-content-end gap-2",
                                button {
                                    class: "btn btn-outline-secondary",
                                    r#type: "button",
                                    onclick: verify,
                                    i { class: "bi bi-plug me-1" }
                                    {i18n.tr("Verify token")}
                                }
                                button {
                                    class: "btn btn-primary",
                                    r#type: "button",
                                    disabled: busy(),
                                    onclick: save,
                                    i { class: "bi bi-check-lg me-1" }
                                    {i18n.tr("Save")}
                                }
                            }
                        }
                    }
                }

                div { class: "col-12 col-lg-7",
                    div { class: "card border-0 shadow-sm rounded-4 h-100",
                        div { class: "card-header bg-transparent border-0 p-4 pb-0 d-flex align-items-center justify-content-between",
                            h5 { class: "mb-0 d-flex align-items-center gap-2",
                                i { class: "bi bi-globe2" }
                                {i18n.tr("Public routes")}
                            }
                            div { class: "d-flex gap-2",
                                button {
                                    class: "btn btn-sm btn-outline-secondary",
                                    r#type: "button",
                                    onclick: move |_| reload(),
                                    i { class: "bi bi-arrow-clockwise" }
                                }
                                button {
                                    class: "btn btn-sm btn-primary",
                                    r#type: "button",
                                    onclick: open_enable,
                                    i { class: "bi bi-plus-lg me-1" }
                                    {i18n.tr("Expose configuration")}
                                }
                            }
                        }
                        div { class: "card-body p-4",
                            if routes.is_empty() {
                                div { class: "text-center py-5 text-muted",
                                    i { class: "bi bi-cloud fs-1 mb-3 d-block opacity-50" }
                                    p { class: "mb-0", {i18n.tr("No Cloudflare routes")} }
                                    p { class: "small", {i18n.tr("Expose a configuration to make it reachable over HTTPS.")} }
                                }
                            } else {
                                div { class: "list-group list-group-flush",
                                    for route in routes.iter() {
                                        div { key: "{api::string_at(route, &[\"config_name\"])}", class: "list-group-item d-flex align-items-center justify-content-between px-0",
                                            div {
                                                strong { {api::string_at(route, &["hostname"])} }
                                                div { class: "small text-muted",
                                                    {format!("{} → 127.0.0.1:{}", api::string_at(route, &["config_name"]), api::f64_at(route, &["service_port"]) as i64)}
                                                }
                                            }
                                            div { class: "d-flex align-items-center gap-2",
                                                span { class: "badge bg-secondary-subtle text-secondary-emphasis",
                                                    {api::string_at(route, &["status"])}
                                                }
                                                button {
                                                    class: "btn btn-sm btn-outline-danger",
                                                    r#type: "button",
                                                    title: i18n.tr("Disable"),
                                                    onclick: {
                                                        let name = api::string_at(route, &["config_name"]);
                                                        move |_| disable.call(name.clone())
                                                    },
                                                    i { class: "bi bi-trash" }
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

            Modal { title: i18n.tr("Expose over Cloudflare"), open: enable_open,
                div { class: "d-flex flex-column gap-3",
                    div {
                        label { class: "form-label small text-muted", {i18n.tr("Configuration")} }
                        select {
                            class: "form-select",
                            value: (target)(),
                            onchange: move |event| target.set(event.value()),
                            for (value, label) in options.iter() {
                                option { key: "{value}", value: "{value}", "{label}" }
                            }
                        }
                    }
                    TextField {
                        label: i18n.tr("Service port"),
                        value: tcp_port,
                        kind: "number".to_string(),
                    }
                    TextField {
                        label: i18n.tr("Hostname"),
                        value: hostname,
                        placeholder: "vpn.example.com".to_string(),
                    }
                    TextField { label: i18n.tr("Tunnel name"), value: tunnel_name }
                    div {
                        label { class: "form-label small text-muted", {i18n.tr("Management")} }
                        select {
                            class: "form-select",
                            value: (managed)(),
                            onchange: move |event| managed.set(event.value()),
                            option { value: "api", {i18n.tr("Cloudflare API")} }
                            option { value: "token", {i18n.tr("Tunnel token")} }
                        }
                    }
                    if managed() == "token" {
                        TextField {
                            label: i18n.tr("Tunnel token"),
                            value: tunnel_token,
                            kind: "password".to_string(),
                        }
                    }
                    div { class: "d-flex justify-content-end gap-2",
                        button {
                            class: "btn btn-outline-secondary",
                            r#type: "button",
                            onclick: move |_| enable_open.set(false),
                            {i18n.tr("Cancel")}
                        }
                        button {
                            class: "btn btn-primary",
                            r#type: "button",
                            disabled: enabling(),
                            onclick: enable,
                            {i18n.tr("Expose")}
                        }
                    }
                }
            }
        }
    }
}
