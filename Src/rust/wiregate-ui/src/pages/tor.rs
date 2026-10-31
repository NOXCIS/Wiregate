// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Tor configuration, transport plugins and process log viewer.

use dioxus::prelude::*;
use serde_json::{json, Value};

use crate::api;
use crate::auth::use_api;
use crate::components::Spinner;
use crate::i18n::use_i18n;
use crate::platform::sleep_ms;
use crate::toast::use_toasts;

#[component]
pub fn TorPage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();

    let mut tab = use_signal(|| "main".to_string());
    let loading = use_signal(|| true);
    let configs = use_signal(|| Value::Null);
    let status = use_signal(|| Value::Null);
    let mut content = use_signal(String::new);
    let mut plugin = use_signal(|| "obfs4".to_string());
    let mut use_bridges = use_signal(|| false);
    let logs = use_signal(String::new);
    let log_files = use_signal(Vec::<String>::new);
    let mut log_file = use_signal(String::new);
    let mut log_lines = use_signal(|| "500".to_string());
    let mut auto_refresh = use_signal(|| false);
    let process_status = use_signal(|| Value::Null);
    let busy = use_signal(|| false);
    let log_busy = use_signal(|| false);
    let error = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut loading = loading;
            let mut configs = configs;
            let mut status = status;
            let mut content = content;
            let mut plugin = plugin;
            let mut use_bridges = use_bridges;
            let mut log_files = log_files;
            let mut log_file = log_file;
            let mut logs = logs;
            let mut process_status = process_status;
            let mut error = error;
            match api.get(api::TOR_CONFIG).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => {
                        content.set(api::string_at(&value, &["configs", "main"]));
                        plugin.set(api::string_at(&value, &["plugins", "main"]));
                        use_bridges.set(content().contains("UseBridges 1"));
                        configs.set(value);
                    }
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            if let Ok(envelope) = api.get(api::TOR_STATUS).await {
                if let Ok(value) = api::envelope(envelope) {
                    status.set(value);
                }
            }
            if let Ok(envelope) = api
                .get_query(api::TOR_LOG_FILES, &[("configType", "main")])
                .await
            {
                if let Ok(value) = api::envelope(envelope) {
                    let names = api::arr(&value.get("files").cloned().unwrap_or(Value::Null))
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>();
                    log_file.set(names.first().cloned().unwrap_or_else(|| "log".to_string()));
                    log_files.set(names);
                }
            }
            let file = (log_file)();
            if let Ok(envelope) = api
                .get_query(
                    api::TOR_LOGS,
                    &[
                        ("configType", "main"),
                        ("lines", "200"),
                        ("file", file.as_str()),
                    ],
                )
                .await
            {
                if let Ok(value) = api::envelope(envelope) {
                    logs.set(api::string_at(&value, &["content"]));
                }
            }
            if let Ok(envelope) = api.get(api::SYSTEM_STATUS).await {
                if let Ok(value) = api::envelope(envelope) {
                    process_status.set(value);
                }
            }
            loading.set(false);
        }
    });

    let switch_tab = {
        let api = api.clone();
        EventHandler::new(move |next: String| {
            tab.set(next.clone());
            content.set(api::string_at(&(configs)(), &["configs", next.as_str()]));
            plugin.set(api::string_at(&(configs)(), &["plugins", next.as_str()]));
            use_bridges.set(content().contains("UseBridges 1"));
            let api = api.clone();
            let mut log_files = log_files;
            let mut log_file = log_file;
            let mut logs = logs;
            spawn(async move {
                logs.set(String::new());
                if let Ok(envelope) = api
                    .get_query(api::TOR_LOG_FILES, &[("configType", next.as_str())])
                    .await
                {
                    if let Ok(value) = api::envelope(envelope) {
                        let names = api::arr(&value.get("files").cloned().unwrap_or(Value::Null))
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>();
                        log_file.set(
                            names
                                .first()
                                .cloned()
                                .unwrap_or_else(|| default_log(&next).to_string()),
                        );
                        log_files.set(names);
                    }
                }
                let file = (log_file)();
                if let Ok(envelope) = api
                    .get_query(
                        api::TOR_LOGS,
                        &[
                            ("configType", next.as_str()),
                            ("lines", "200"),
                            ("file", file.as_str()),
                        ],
                    )
                    .await
                {
                    if let Ok(value) = api::envelope(envelope) {
                        logs.set(api::string_at(&value, &["content"]));
                    }
                }
            });
        })
    };

    let save_config = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = json!({ "type": (tab)(), "content": (content)() });
            let mut busy = busy;
            let mut status = status;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::TOR_CONFIG_UPDATE, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Tor configuration updated"));
                            if let Ok(envelope) = api.get(api::TOR_STATUS).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    status.set(value);
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(false);
            });
        }
    };

    let apply_plugin = {
        let api = api.clone();
        EventHandler::new(move |_: ()| {
            let api = api.clone();
            let body = json!({
                "configType": (tab)(),
                "plugin": (plugin)(),
                "useBridges": (use_bridges)(),
            });
            let mut busy = busy;
            let mut content = content;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::TOR_PLUGIN_UPDATE, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            let updated = api::string_at(&value, &["config"]);
                            if !updated.is_empty() {
                                content.set(updated);
                            }
                            toasts.success(i18n.tr("Transport plugin applied"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(false);
            });
        })
    };

    let select_plugin = {
        EventHandler::new(move |next: String| {
            plugin.set(next);
            apply_plugin.call(());
        })
    };

    let toggle_bridges = {
        EventHandler::new(move |_: ()| {
            use_bridges.set(!use_bridges());
            apply_plugin.call(());
        })
    };

    let refresh_bridges = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = json!({ "plugin": (plugin)(), "configType": (tab)() });
            let mut busy = busy;
            let mut content = content;
            let mut use_bridges = use_bridges;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::TOR_BRIDGES_REFRESH, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            let updated = api::string_at(&value, &["config"]);
                            if !updated.is_empty() {
                                content.set(updated);
                            }
                            use_bridges.set(true);
                            toasts.success(i18n.tr("Bridge list refreshed"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(false);
            });
        }
    };

    let control = {
        let api = api.clone();
        EventHandler::new(move |action: String| {
            let api = api.clone();
            let body = json!({ "action": action.clone(), "configType": (tab)() });
            let mut status = status;
            let toasts = toasts;
            spawn(async move {
                match api.post(api::TOR_CONTROL, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(format!("Tor {action} requested"));
                            if let Ok(envelope) = api.get(api::TOR_STATUS).await {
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

    let load_logs = {
        let api = api.clone();
        EventHandler::new(move |file: String| {
            let api = api.clone();
            let config_type = (tab)();
            let lines = (log_lines)();
            log_file.set(file.clone());
            let mut logs = logs;
            let mut log_busy = log_busy;
            log_busy.set(true);
            spawn(async move {
                if let Ok(envelope) = api
                    .get_query(
                        api::TOR_LOGS,
                        &[
                            ("configType", config_type.as_str()),
                            ("lines", lines.as_str()),
                            ("file", file.as_str()),
                        ],
                    )
                    .await
                {
                    if let Ok(value) = api::envelope(envelope) {
                        logs.set(api::string_at(&value, &["content"]));
                    }
                }
                log_busy.set(false);
            });
        })
    };

    let clear_logs = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = json!({ "configType": (tab)(), "file": (log_file)() });
            let mut logs = logs;
            let toasts = toasts;
            spawn(async move {
                match api.post(api::TOR_LOGS_CLEAR, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            logs.set(String::new());
                            toasts.success(i18n.tr("Log file cleared"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        }
    };

    let auto_refresh_loop = move || async move {
        if !auto_refresh() {
            return;
        }
        loop {
            sleep_ms(5_000).await;
            if !auto_refresh() {
                break;
            }
            load_logs.call(log_file());
        }
    };
    use_future(auto_refresh_loop);

    let current = (tab)();
    let running = api::bool_at(&status(), &[current.as_str()]);
    let cpu_percent = api::f64_at(&process_status(), &["cpu", "cpu_percent"]);
    let processes = process_status()
        .get("process")
        .and_then(|process| process.get("cpu_top_10"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let reload_config = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let config_type = (tab)();
            let mut content = content;
            let mut plugin = plugin;
            let mut use_bridges = use_bridges;
            let toasts = toasts;
            spawn(async move {
                if let Ok(envelope) = api.get(api::TOR_CONFIG).await {
                    if let Ok(value) = api::envelope(envelope) {
                        content.set(api::string_at(&value, &["configs", config_type.as_str()]));
                        plugin.set(api::string_at(&value, &["plugins", config_type.as_str()]));
                        use_bridges.set(content().contains("UseBridges 1"));
                        toasts.success(i18n.tr("Tor configuration reloaded"));
                    }
                }
            });
        }
    };

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-fluid px-lg-4",
                h3 { class: "mb-3 text-body", {i18n.tr("Tor Configuration")} }

                if let Some(message) = (error)() {
                    div { class: "alert alert-danger", "{message}" }
                }

                if *loading.read() {
                    Spinner { label: i18n.tr("Loading Tor configuration…") }
                } else {
                    div { class: "row",
                        div { class: "col-12 mb-3",
                            div { class: "card shadow-sm",
                                div { class: "card-body",
                                    div { class: "row",
                                        div { class: "col-sm-12 d-flex flex-column gap-3",
                                            div { class: "d-flex align-items-center",
                                                h3 { class: "text-muted mb-0",
                                                    i { class: "bi bi-cpu-fill me-2" }
                                                    {i18n.tr("CPU")}
                                                }
                                                h3 { class: "ms-auto text-muted mb-0",
                                                    "{cpu_percent:.1}%"
                                                }
                                            }
                                            div { class: "progress", role: "progressbar", style: "height: 10px;",
                                                div {
                                                    class: "progress-bar",
                                                    style: "width: {cpu_percent}%;",
                                                }
                                            }
                                            h5 { class: "mb-0 text-body", {i18n.tr("Processes")} }
                                            div { class: "position-relative", style: "height: 200px; overflow-y: auto;",
                                                div { class: "text-muted process-container",
                                                    for process in processes.iter() {
                                                        div {
                                                            key: "{api::string_at(process, &[\"pid\"])}",
                                                            class: if api::string_at(process, &["name"]).to_ascii_lowercase().contains("tor") {
                                                                "mb-1 d-flex gap-5 text-danger"
                                                            } else {
                                                                "mb-1 d-flex gap-5"
                                                            },
                                                            small { class: "process-title",
                                                                i { class: "bi bi-code-square me-2" }
                                                                samp {
                                                                    {
                                                                        let command = api::string_at(process, &["command"]);
                                                                        if command.is_empty() { api::string_at(process, &["name"]) } else { command }
                                                                    }
                                                                }
                                                            }
                                                            small { class: "ms-auto",
                                                                "{api::f64_at(process, &[\"cpu_percent\"]):.1}%"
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

                        div { class: "col-12",
                            div { class: "card shadow-sm",
                                div { class: "card-header d-flex justify-content-between align-items-center flex-wrap gap-2",
                                    h5 { class: "mb-0", "Tor Configuration Manager" }
                                    div { class: "d-flex align-items-center gap-3 flex-wrap",
                                        span {
                                            span { class: "text-warning", {i18n.tr("Current:")} }
                                            " "
                                            span { class: "text-danger",
                                                if current == "main" {
                                                    "Main Torrc"
                                                } else {
                                                    "DNS Torrc"
                                                }
                                            }
                                        }
                                        div { class: "btn-group",
                                            button {
                                                class: if current == "main" { "btn tor-config-btn-active" } else { "btn tor-config-btn-inactive" },
                                                r#type: "button",
                                                disabled: *loading.read(),
                                                onclick: move |_| switch_tab.call("main".to_string()),
                                                "Main Torrc"
                                            }
                                            button {
                                                class: if current == "dns" { "btn tor-config-btn-active" } else { "btn tor-config-btn-inactive" },
                                                r#type: "button",
                                                disabled: *loading.read(),
                                                onclick: move |_| switch_tab.call("dns".to_string()),
                                                "DNS Torrc"
                                            }
                                        }
                                    }
                                }
                                div { class: "card-body",
                                    div { class: "mb-3",
                                        div { class: "d-flex justify-content-between align-items-center mb-2",
                                            span { class: "form-label mb-0", role: "heading", aria_level: "2",
                                                "Tor Process Control"
                                            }
                                            div { class: "d-flex align-items-center",
                                                span { class: "me-2", {i18n.tr("Status:")} }
                                                span {
                                                    class: if running { "badge bg-success" } else { "badge bg-danger" },
                                                    if running {
                                                        {i18n.tr("Running")}
                                                    } else {
                                                        {i18n.tr("Stopped")}
                                                    }
                                                }
                                            }
                                        }
                                        button {
                                            class: if running { "btn w-100 btn-danger" } else { "btn w-100 btn-success" },
                                            r#type: "button",
                                            disabled: busy(),
                                            onclick: move |_| {
                                                let action = if running { "stop" } else { "start" };
                                                control.call(action.to_string());
                                            },
                                            i {
                                                class: if running { "bi bi-stop-fill" } else { "bi bi-play-fill" }
                                            }
                                            if running {
                                                {format!("{} {}", i18n.tr("Stop"), if current == "main" { "Main" } else { "DNS" })}
                                            } else {
                                                {format!("{} {}", i18n.tr("Start"), if current == "main" { "Main" } else { "DNS" })}
                                            }
                                        }
                                    }

                                    div { class: "mb-3",
                                        div { class: "mb-3 d-flex gap-2 align-items-center",
                                            button {
                                                class: if use_bridges() { "btn tor-bridge-btn-active" } else { "btn tor-bridge-btn-inactive" },
                                                r#type: "button",
                                                disabled: *loading.read(),
                                                onclick: move |_| toggle_bridges.call(()),
                                                i {
                                                    class: if use_bridges() { "bi bi-shield-check" } else { "bi bi-shield-x" }
                                                }
                                                if use_bridges() {
                                                    {i18n.tr("Bridges Enabled")}
                                                } else {
                                                    {i18n.tr("Bridges Disabled")}
                                                }
                                            }
                                            if use_bridges() && plugin() != "snowflake" {
                                                button {
                                                    class: "btn tor-refresh-btn-inactive btn-reload",
                                                    r#type: "button",
                                                    disabled: busy(),
                                                    onclick: refresh_bridges,
                                                    i { class: "bi bi-arrow-repeat me-1" }
                                                    {i18n.tr("Refresh Bridges")}
                                                }
                                            }
                                        }
                                    }
                                    div { class: "mb-3",
                                        div { class: "d-flex justify-content-between align-items-center mb-2",
                                            span { class: "form-label mb-0", role: "heading", aria_level: "2",
                                                "Tor Plugin"
                                            }
                                        }
                                        div { class: "btn-group w-100",
                                            for name in ["obfs4", "webtunnel", "snowflake"] {
                                                button {
                                                    key: "{name}",
                                                    class: if plugin() == name { "btn tor-plugin-btn-active" } else { "btn tor-plugin-btn-inactive" },
                                                    r#type: "button",
                                                    disabled: *loading.read(),
                                                    onclick: move |_| select_plugin.call(name.to_string()),
                                                    "{name}"
                                                }
                                            }
                                        }
                                    }

                                    div { class: "form-group",
                                        label { class: "form-label", r#for: "torConfigEditor",
                                            "Configuration"
                                        }
                                        textarea {
                                            class: "form-control font-monospace",
                                            id: "torConfigEditor",
                                            name: "torConfig",
                                            rows: "30",
                                            style: "resize: vertical;",
                                            disabled: *loading.read(),
                                            value: (content)(),
                                            oninput: move |event| content.set(event.value()),
                                        }
                                    }
                                }
                                div { class: "card-footer",
                                    div { class: "d-flex justify-content-between",
                                        button {
                                            class: "btn tor-footer-btn-inactive",
                                            r#type: "button",
                                            disabled: busy(),
                                            onclick: reload_config,
                                            i { class: "bi bi-arrow-clockwise me-1" }
                                            "Refresh Tor Config File"
                                        }
                                        button {
                                            class: "btn tor-footer-btn-inactive",
                                            r#type: "button",
                                            disabled: busy(),
                                            onclick: save_config,
                                            i { class: "bi bi-save me-1" }
                                            if busy() {
                                                {i18n.tr("Saving...")}
                                            } else {
                                                "Save & Reload Tor"
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "col-12 mt-3",
                            div { class: "card shadow-sm",
                                div { class: "card-header d-flex justify-content-between align-items-center flex-wrap gap-2",
                                    h5 { class: "mb-0",
                                        if current == "main" {
                                            "Main Tor Logs"
                                        } else {
                                            "DNS Tor Logs"
                                        }
                                    }
                                    div { class: "d-flex align-items-center gap-2 flex-wrap",
                                        select {
                                            class: "form-select form-select-sm",
                                            style: "width: auto;",
                                            disabled: *loading.read(),
                                            value: (log_lines)(),
                                            onchange: move |event| {
                                                log_lines.set(event.value());
                                                load_logs.call(log_file());
                                            },
                                            option { value: "50", "Last 50 lines" }
                                            option { value: "100", "Last 100 lines" }
                                            option { value: "500", "Last 500 lines" }
                                            option { value: "1000", "Last 1000 lines" }
                                        }
                                        select {
                                            class: "form-select form-select-sm",
                                            style: "width: auto;",
                                            disabled: *loading.read() || log_files().is_empty(),
                                            value: (log_file)(),
                                            onchange: move |event| load_logs.call(event.value()),
                                            for file in log_files() {
                                                option { key: "{file}", value: "{file}", "{file}" }
                                            }
                                        }
                                        button {
                                            class: "btn btn-sm btn-outline-primary",
                                            r#type: "button",
                                            disabled: *loading.read(),
                                            onclick: move |_| load_logs.call(log_file()),
                                            i { class: "bi bi-arrow-clockwise" }
                                            "Refresh"
                                        }
                                        button {
                                            class: if auto_refresh() { "btn btn-sm btn-success" } else { "btn btn-sm btn-outline-secondary" },
                                            r#type: "button",
                                            disabled: *loading.read(),
                                            onclick: move |_| auto_refresh.set(!auto_refresh()),
                                            i {
                                                class: if auto_refresh() { "bi bi-play-fill" } else { "bi bi-pause-fill" }
                                            }
                                            if auto_refresh() {
                                                "Auto-refresh On"
                                            } else {
                                                "Auto-refresh Off"
                                            }
                                        }
                                        button {
                                            class: "btn btn-sm btn-outline-danger",
                                            r#type: "button",
                                            disabled: *loading.read() || log_file().is_empty(),
                                            onclick: clear_logs,
                                            i { class: "bi bi-trash" }
                                            "Clear"
                                        }
                                    }
                                }
                                div { class: "card-body p-0",
                                    div { class: "log-container",
                                        pre {
                                            class: if log_busy() { "log-content loading" } else { "log-content" },
                                            if (logs)().is_empty() {
                                                "No logs available"
                                            } else {
                                                {(logs)()}
                                            }
                                        }
                                        if log_busy() {
                                            div { class: "log-overlay",
                                                div { class: "spinner-border text-primary", role: "status",
                                                    span { class: "visually-hidden", "Loading..." }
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

fn default_log(config_type: &str) -> &'static str {
    if config_type == "dns" {
        "dnslog"
    } else {
        "log"
    }
}
