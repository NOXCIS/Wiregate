// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_domain::keys::generate_private_key;
use wiregate_types::ConfigurationDto;

use crate::api;
use crate::auth::use_api;
use crate::components::{ConfirmDialog, Modal, ProtocolBadge, SystemStatusWidget, TextField};
use crate::i18n::use_i18n;
use crate::live::use_live;
use crate::router::Route;
use crate::toast::use_toasts;
use crate::use_services;

fn usage_gb(value: f64) -> String {
    if value > 0.0 {
        format!("{value:.4}")
    } else {
        "0".to_string()
    }
}

/// Approximate peer slots advertised by the original new-configuration badge:
/// usable hosts minus the address owned by the interface itself.
fn available_ip_count(address: &str) -> u128 {
    use std::str::FromStr;

    match ipnet::IpNet::from_str(address.trim()) {
        Ok(ipnet::IpNet::V4(network)) => {
            let size = 1u128 << (32 - network.prefix_len());
            let usable = if network.prefix_len() >= 31 {
                size
            } else {
                size.saturating_sub(2)
            };
            usable.saturating_sub(1)
        }
        Ok(ipnet::IpNet::V6(network)) => {
            let size = 1u128
                .checked_shl(128 - u32::from(network.prefix_len()))
                .unwrap_or(u128::MAX);
            size.saturating_sub(1)
        }
        Err(_) => 0,
    }
}

fn sort_preference(platform: &dyn crate::platform::Platform) -> (String, bool) {
    let Some(raw) = platform.store_get("ConfigurationListSort") else {
        return ("Name".to_string(), true);
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return ("Name".to_string(), true);
    };
    let key = value
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("Name")
        .to_string();
    let ascending = value
        .get("order")
        .and_then(Value::as_str)
        .map(|order| order != "desc")
        .unwrap_or(true);
    (key, ascending)
}

fn badge_preference(platform: &dyn crate::platform::Platform) -> bool {
    platform
        .store_get("ConfigurationListShowProtocolBadges")
        .and_then(|raw| serde_json::from_str::<bool>(&raw).ok())
        .unwrap_or(true)
}

#[component]
pub fn ConfigListPage() -> Element {
    let api = use_api();
    let services = use_services();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let live = use_live();

    let (initial_sort, initial_ascending) = sort_preference(services.platform.as_ref());
    let mut sort_key = use_signal(|| initial_sort);
    let mut sort_ascending = use_signal(|| initial_ascending);
    let mut show_badges = use_signal(|| badge_preference(services.platform.as_ref()));
    let mut protocol_filter = use_signal(|| Option::<String>::None);
    let mut search_key = use_signal(String::new);

    let mut configurations = use_signal(Vec::<ConfigurationDto>::new);
    let mut loading = use_signal(|| true);
    let mut error = use_signal(|| Option::<String>::None);
    let busy = use_signal(|| Option::<String>::None);
    let mut rename_open = use_signal(|| false);
    let mut rename_target = use_signal(|| Option::<String>::None);
    let mut rename_value = use_signal(String::new);
    let mut delete_open = use_signal(|| false);
    let mut delete_target = use_signal(|| Option::<String>::None);
    let delete_busy = use_signal(|| false);

    let api_load = api.clone();
    use_future(move || {
        let api_load = api_load.clone();
        async move {
            let mut configurations = configurations;
            let mut loading = loading;
            let mut error = error;
            match api_load.get(api::CONFIGURATIONS).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => match serde_json::from_value::<Vec<ConfigurationDto>>(data) {
                        Ok(items) => configurations.set(items),
                        Err(parse_error) => error.set(Some(format!(
                            "Unable to read configurations: {parse_error}"
                        ))),
                    },
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loading.set(false);
        }
    });

    // The dashboard WebSocket pushes the full configuration list every couple
    // of seconds; keep the cards in sync without extra polling.
    use_effect(move || {
        let pushed = (live.configurations)();
        if pushed.is_empty() {
            return;
        }
        if let Ok(items) = serde_json::from_value::<Vec<ConfigurationDto>>(Value::Array(pushed)) {
            configurations.set(items);
            loading.set(false);
        }
    });

    let api_toggle = api.clone();
    let api_download = api.clone();
    let api_rename = api.clone();
    let api_delete = api.clone();
    let services_download = services.clone();

    let on_toggle = EventHandler::new(move |name: String| {
        let api = api_toggle.clone();
        let mut busy = busy;
        let mut configurations = configurations;
        let mut error = error;
        let toasts = toasts;
        busy.set(Some(name.clone()));
        spawn(async move {
            let result = api
                .get_query(api::CONFIG_TOGGLE, &[("configurationName", name.as_str())])
                .await;
            match result {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => {
                        let status = value.as_bool().unwrap_or(false);
                        {
                            let mut items = configurations.write();
                            if let Some(item) = items.iter_mut().find(|item| item.name == name) {
                                item.status = status;
                            }
                        }
                        toasts.success(if status {
                            format!("{name} is now running")
                        } else {
                            format!("{name} has been stopped")
                        });
                    }
                    Err(message) => {
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
            busy.set(None);
        });
    });

    let on_download = EventHandler::new(move |name: String| {
        let api = api_download.clone();
        let platform = services_download.platform.clone();
        let toasts = toasts;
        spawn(async move {
            match api
                .get_query(api::CONFIG_RAW, &[("configurationName", name.as_str())])
                .await
            {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        let content = api::string_at(&data, &["content"]);
                        if content.is_empty() {
                            toasts.danger("The configuration file is empty".to_string());
                        } else {
                            platform.download_bytes(
                                &format!("{name}.conf"),
                                content.as_bytes(),
                                "text/plain",
                            );
                            toasts.success(format!("Downloaded {name}.conf"));
                        }
                    }
                    Err(message) => toasts.danger(message),
                },
                Err(api_error) => toasts.danger(api_error.message()),
            }
        });
    });

    let on_rename = EventHandler::new(move |name: String| {
        rename_value.set(name.clone());
        rename_target.set(Some(name));
        rename_open.set(true);
    });

    let on_delete = EventHandler::new(move |name: String| {
        delete_target.set(Some(name));
        delete_open.set(true);
    });

    let platform_sort = services.platform.clone();
    let on_sort = EventHandler::new(move |key: String| {
        if sort_key() == key {
            sort_ascending.set(!sort_ascending());
        } else {
            sort_key.set(key);
        }
        let order = if sort_ascending() { "asc" } else { "desc" };
        platform_sort.store_set(
            "ConfigurationListSort",
            &json!({ "key": sort_key(), "order": order }).to_string(),
        );
    });

    let platform_badges = services.platform.clone();
    let on_toggle_badges = move |_| {
        show_badges.set(!show_badges());
        platform_badges.store_set(
            "ConfigurationListShowProtocolBadges",
            &show_badges().to_string(),
        );
    };

    let on_filter = EventHandler::new(move |protocol: String| {
        if protocol_filter().as_deref() == Some(protocol.as_str()) {
            protocol_filter.set(None);
        } else {
            protocol_filter.set(Some(protocol));
        }
    });

    let confirm_rename = move |_| {
        let Some(name) = rename_target() else {
            return;
        };
        let new_name = rename_value.read().trim().to_string();
        if new_name.is_empty() || new_name == name {
            rename_open.set(false);
            return;
        }
        let api = api_rename.clone();
        let mut configurations = configurations;
        let mut rename_open = rename_open;
        let mut error = error;
        let toasts = toasts;
        spawn(async move {
            let body = json!({ "Name": name, "NewConfigurationName": new_name });
            match api.post(api::CONFIG_RENAME, body).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        {
                            let mut items = configurations.write();
                            if let Some(item) = items.iter_mut().find(|item| item.name == name) {
                                item.name = new_name.clone();
                            }
                        }
                        rename_open.set(false);
                        toasts.success(format!("Renamed {name} to {new_name}"));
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
        });
    };

    let confirm_delete = move |_| {
        let Some(name) = delete_target() else {
            return;
        };
        let api = api_delete.clone();
        let mut configurations = configurations;
        let mut delete_open = delete_open;
        let mut delete_busy = delete_busy;
        let mut error = error;
        let toasts = toasts;
        delete_busy.set(true);
        spawn(async move {
            match api.post(api::CONFIG_DELETE, json!({ "Name": name })).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        configurations.write().retain(|item| item.name != name);
                        delete_open.set(false);
                        delete_busy.set(false);
                        toasts.success(format!("Deleted {name}"));
                    }
                    Err(message) => {
                        delete_busy.set(false);
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                },
                Err(api_error) => {
                    delete_busy.set(false);
                    let message = api_error.message();
                    error.set(Some(message.clone()));
                    toasts.danger(message);
                }
            }
        });
    };

    let all_items = configurations();
    let search = search_key().to_lowercase();
    let filter = protocol_filter();
    let mut shown = all_items
        .iter()
        .filter(|item| {
            if !search.is_empty()
                && !item.name.to_lowercase().contains(&search)
                && !item.public_key.to_lowercase().contains(&search)
            {
                return false;
            }
            match filter.as_deref() {
                Some("tor") => item.has_tor,
                Some(protocol) => item.protocol.eq_ignore_ascii_case(protocol),
                None => true,
            }
        })
        .cloned()
        .collect::<Vec<_>>();

    let key = sort_key();
    let ascending = sort_ascending();
    shown.sort_by(|left, right| {
        let ordering = match key.as_str() {
            "Status" => left.status.cmp(&right.status),
            "DataUsage.Total" => left
                .data_usage
                .total
                .partial_cmp(&right.data_usage.total)
                .unwrap_or(std::cmp::Ordering::Equal),
            _ => left.name.cmp(&right.name),
        };
        if ascending {
            ordering
        } else {
            ordering.reverse()
        }
    });

    let sort_options = [
        ("Name", i18n.tr("Name")),
        ("Status", i18n.tr("Status")),
        ("DataUsage.Total", i18n.tr("Total Usage")),
    ];

    rsx! {
        div { class: "mt-md-5 mt-3",
            div { class: "container-md",
                SystemStatusWidget {}

                div { class: "d-flex mb-4 configurationListTitle align-items-md-center gap-3 flex-column flex-md-row",
                    h2 { class: "text-body d-flex mb-0", {i18n.tr("Configurations")} }
                    Link {
                        to: Route::NewConfiguration {},
                        class: "ms-md-auto py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                        i { class: "bi bi-plus-circle me-2" }
                        {i18n.tr("Configuration")}
                    }
                    Link {
                        to: Route::RestoreConfiguration {},
                        class: "py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                        i { class: "bi bi-clock-history me-2" }
                        {i18n.tr("Restore")}
                    }
                }

                if !*loading.read() {
                    div { class: "text-body filter mb-3 d-flex gap-2 flex-column flex-md-row",
                        div { class: "d-flex align-items-center gap-2 gap-md-3 flex-wrap",
                            small { class: "text-muted flex-shrink-0", {i18n.tr("Sort By")} }
                            for (value , label) in sort_options {
                                a {
                                    key: "{value}",
                                    role: "button",
                                    class: if sort_key() == value {
                                        "px-2 py-1 rounded-3 sort-btn-active"
                                    } else {
                                        "px-2 py-1 rounded-3 sort-btn-inactive"
                                    },
                                    onclick: move |_| on_sort.call(value.to_string()),
                                    small {
                                        if sort_key() == value {
                                            i {
                                                class: if sort_ascending() {
                                                    "bi bi-sort-up me-2"
                                                } else {
                                                    "bi bi-sort-down me-2"
                                                }
                                            }
                                        }
                                        "{label}"
                                    }
                                }
                            }
                            a {
                                role: "button",
                                class: if show_badges() {
                                    "px-2 py-1 rounded-3 visibility-btn-active"
                                } else {
                                    "px-2 py-1 rounded-3 visibility-btn-inactive"
                                },
                                title: if show_badges() {
                                    "Hide Protocol Badges"
                                } else {
                                    "Show Protocol Badges"
                                },
                                onclick: on_toggle_badges,
                                small {
                                    i {
                                        class: if show_badges() { "bi bi-eye" } else { "bi bi-eye-slash" }
                                    }
                                }
                            }
                            for protocol in ["wg", "awg", "tor"] {
                                a {
                                    key: "{protocol}",
                                    role: "button",
                                    class: if protocol_filter().as_deref() == Some(protocol) {
                                        "px-2 py-1 rounded-3 protocol-btn-active"
                                    } else {
                                        "px-2 py-1 rounded-3 protocol-btn-inactive"
                                    },
                                    onclick: move |_| on_filter.call(protocol.to_string()),
                                    small {
                                        if protocol == "wg" {
                                            "WG"
                                        } else if protocol == "awg" {
                                            "AWG"
                                        } else {
                                            "Tor"
                                        }
                                    }
                                }
                            }
                            div { class: "d-flex align-items-center flex-grow-1 flex-md-grow-0",
                                label { class: "text-muted", r#for: "configurationSearch",
                                    i { class: "bi bi-search me-2" }
                                }
                                input {
                                    class: "form-control form-control-sm rounded-3",
                                    id: "configurationSearch",
                                    style: "min-width: 150px;",
                                    value: "{search_key}",
                                    oninput: move |event| search_key.set(event.value()),
                                }
                            }
                        }
                    }
                }

                if let Some(message) = error() {
                    div { class: "alert alert-danger d-flex align-items-center gap-2 rounded-3",
                        i { class: "bi bi-exclamation-triangle" }
                        span { "{message}" }
                        button {
                            r#type: "button",
                            class: "btn-close ms-auto",
                            aria_label: "Close",
                            onclick: move |_| error.set(None),
                        }
                    }
                }

                div { class: "d-flex flex-column gap-3 mb-4",
                    if *loading.read() {
                        for index in 0..3 {
                            div { key: "{index}", class: "card skeleton-card",
                                div { class: "card-body",
                                    div { class: "d-flex justify-content-between align-items-start mb-3",
                                        div {
                                            class: "skeleton-line",
                                            style: "width: 200px; height: 24px;",
                                        }
                                        div {
                                            class: "skeleton-line",
                                            style: "width: 80px; height: 32px;",
                                        }
                                    }
                                    div {
                                        class: "skeleton-line mb-2",
                                        style: "width: 100%; height: 16px;",
                                    }
                                    div {
                                        class: "skeleton-line mb-2",
                                        style: "width: 80%; height: 16px;",
                                    }
                                    div { class: "d-flex gap-2",
                                        div {
                                            class: "skeleton-line",
                                            style: "width: 100px; height: 20px;",
                                        }
                                        div {
                                            class: "skeleton-line",
                                            style: "width: 100px; height: 20px;",
                                        }
                                        div {
                                            class: "skeleton-line",
                                            style: "width: 100px; height: 20px;",
                                        }
                                    }
                                }
                            }
                        }
                    } else if all_items.is_empty() {
                        p { class: "text-muted",
                            {i18n.tr("You don't have any Configurations yet. Please check the configuration folder or change it in Settings. By default the folder is /etc/wireguard.")}
                        }
                    } else {
                        for configuration in shown.iter().cloned() {
                            ConfigCard {
                                key: "{configuration.name}",
                                configuration: configuration.clone(),
                                show_protocol_badges: show_badges(),
                                busy_for: busy(),
                                on_toggle,
                                on_download,
                                on_rename,
                                on_delete,
                            }
                        }
                    }
                }
            }
        }

        Modal {
            title: i18n.tr("Rename configuration"),
            open: rename_open,
            div { class: "d-flex flex-column gap-3",
                TextField {
                    label: i18n.tr("New name"),
                    value: rename_value,
                    required: true,
                }
                div { class: "d-flex justify-content-end gap-2",
                    button {
                        r#type: "button",
                        class: "btn bg-primary-subtle text-primary-emphasis rounded-3 border border-1 border-primary-subtle",
                        onclick: move |_| rename_open.set(false),
                        {i18n.tr("Cancel")}
                    }
                    button {
                        r#type: "button",
                        class: "btn btn-dark btn-brand rounded-3",
                        onclick: confirm_rename,
                        {i18n.tr("Rename")}
                    }
                }
            }
        }

        ConfirmDialog {
            title: i18n.tr("Delete configuration"),
            message: match delete_target() {
                Some(name) => format!(
                    "{} {name}? {}",
                    i18n.tr("Delete"),
                    i18n.tr("This permanently removes the interface, its peers, and its backups and cannot be undone.")
                ),
                None => i18n.tr("Delete this configuration?"),
            },
            open: delete_open,
            busy: *delete_busy.read(),
            confirm_label: i18n.tr("Delete"),
            onconfirm: confirm_delete,
        }
    }
}

#[component]
fn ConfigCard(
    configuration: ConfigurationDto,
    show_protocol_badges: bool,
    busy_for: Option<String>,
    on_toggle: EventHandler<String>,
    on_download: EventHandler<String>,
    on_rename: EventHandler<String>,
    on_delete: EventHandler<String>,
) -> Element {
    let i18n = use_i18n();
    let name = configuration.name.clone();
    let active = configuration.status;
    let busy = busy_for.as_deref() == Some(name.as_str());
    let toggle_name = name.clone();
    let download_name = name.clone();
    let rename_name = name.clone();
    let delete_name = name.clone();
    let switch_id = format!("switch{}", configuration.private_key);
    let mut menu_open = use_signal(|| false);
    let protocol = if configuration.protocol.is_empty() {
        "wg".to_string()
    } else {
        configuration.protocol.clone()
    };

    rsx! {
        div { class: "card conf_card rounded-3 shadow text-decoration-none",
            Link {
                to: Route::Peers { id: name.clone() },
                class: "card-body d-flex align-items-center gap-3 flex-wrap text-decoration-none",
                h6 { class: "mb-0",
                    span { class: if active { "dot active" } else { "dot" } }
                }
                h6 { class: "card-title mb-0 d-flex align-items-center gap-2",
                    samp { "{name}" }
                    if show_protocol_badges {
                        small {
                            ProtocolBadge {
                                protocol: protocol.clone(),
                                has_tor: configuration.has_tor,
                                mini: true,
                            }
                        }
                    }
                }
                h6 { class: "mb-0 ms-auto",
                    i { class: "bi bi-chevron-right" }
                }
            }
            div { class: "card-footer d-flex gap-2 flex-column",
                div { class: "row",
                    small { class: "col-6 col-md-3",
                        i { class: "bi bi-arrow-down-up me-2" }
                        "{usage_gb(configuration.data_usage.total)} GB"
                    }
                    small { class: "text-primary-emphasis col-6 col-md-3",
                        i { class: "bi bi-arrow-down me-2" }
                        "{usage_gb(configuration.data_usage.receive)} GB"
                    }
                    small { class: "text-success-emphasis col-6 col-md-3",
                        i { class: "bi bi-arrow-up me-2" }
                        "{usage_gb(configuration.data_usage.sent)} GB"
                    }
                    small { class: "text-md-end col-6 col-md-3",
                        span {
                            class: if configuration.connected_peers > 0 { "dot me-2 active" } else { "dot me-2" }
                        }
                        "{configuration.connected_peers} / {configuration.total_peers} "
                        {i18n.tr("Peers")}
                    }
                }
                div { class: "d-flex align-items-center gap-2",
                    small { class: "text-muted",
                        strong { style: "word-break: keep-all", {i18n.tr("Public Key")} }
                    }
                    small { class: "mb-0 d-block d-lg-inline-block",
                        samp { style: "line-break: anywhere", "{configuration.public_key}" }
                    }
                    div { class: "form-check form-switch ms-auto",
                        label {
                            class: "form-check-label",
                            style: "cursor: pointer;",
                            r#for: "{switch_id}",
                            if busy {
                                if active {
                                    {i18n.tr("Turning Off...")}
                                } else {
                                    {i18n.tr("Turning On...")}
                                }
                                span {
                                    class: "spinner-border spinner-border-sm ms-2",
                                    aria_hidden: "true",
                                }
                            } else if active {
                                {i18n.tr("On")}
                            } else {
                                {i18n.tr("Off")}
                            }
                        }
                        input {
                            class: "form-check-input",
                            style: "cursor: pointer;",
                            disabled: busy,
                            r#type: "checkbox",
                            role: "switch",
                            id: "{switch_id}",
                            checked: active,
                            onchange: move |_| on_toggle.call(toggle_name.clone()),
                        }
                    }
                    div { class: "dropdown",
                        button {
                            class: "btn btn-sm btn-link text-body p-1 border-0",
                            r#type: "button",
                            title: i18n.tr("Configuration actions"),
                            aria_label: i18n.tr("Configuration actions"),
                            aria_expanded: menu_open(),
                            onclick: move |_| menu_open.set(!menu_open()),
                            i { class: "bi bi-three-dots-vertical" }
                        }
                        if menu_open() {
                            div {
                                class: "dropdown-menu dropdown-menu-end show shadow",
                                style: "position: absolute; z-index: 1050;",
                                button {
                                    class: "dropdown-item d-flex align-items-center gap-2",
                                    r#type: "button",
                                    onclick: move |_| {
                                        menu_open.set(false);
                                        on_download.call(download_name.clone());
                                    },
                                    i { class: "bi bi-cloud-arrow-down" }
                                    {i18n.tr("Download")}
                                }
                                button {
                                    class: "dropdown-item d-flex align-items-center gap-2",
                                    r#type: "button",
                                    onclick: move |_| {
                                        menu_open.set(false);
                                        on_rename.call(rename_name.clone());
                                    },
                                    i { class: "bi bi-pencil-square" }
                                    {i18n.tr("Rename")}
                                }
                                button {
                                    class: "dropdown-item d-flex align-items-center gap-2 text-danger",
                                    r#type: "button",
                                    onclick: move |_| {
                                        menu_open.set(false);
                                        on_delete.call(delete_name.clone());
                                    },
                                    i { class: "bi bi-trash" }
                                    {i18n.tr("Delete")}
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
pub fn NewConfigurationPage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let navigator = navigator();

    let mut name = use_signal(String::new);
    let mut address = use_signal(|| "10.8.0.1/24".to_string());
    let mut port = use_signal(|| "51820".to_string());
    let mut protocol = use_signal(|| "wg".to_string());
    let mut advanced = use_signal(|| false);
    let initial_private = use_hook(generate_private_key);
    let mut private_key = use_signal(|| initial_private.clone());
    let mut public_key =
        use_signal(|| wiregate_domain::keys::public_key(&initial_private).unwrap_or_default());
    let jc = use_signal(|| "4".to_string());
    let jmin = use_signal(|| "50".to_string());
    let jmax = use_signal(|| "1000".to_string());
    let s1 = use_signal(|| "64".to_string());
    let s2 = use_signal(|| "32".to_string());
    let h1 = use_signal(|| "1000001".to_string());
    let h2 = use_signal(|| "1000002".to_string());
    let h3 = use_signal(|| "1000003".to_string());
    let h4 = use_signal(|| "1000004".to_string());
    let busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);

    let regenerate_keys = EventHandler::new(move |_: ()| {
        let key = generate_private_key();
        private_key.set(key.clone());
        public_key.set(wiregate_domain::keys::public_key(&key).unwrap_or_default());
    });
    let update_private_key = EventHandler::new(move |value: String| {
        let derived = wiregate_domain::keys::public_key(&value).unwrap_or_default();
        public_key.set(derived);
        private_key.set(value);
    });

    let is_awg = protocol().eq_ignore_ascii_case("awg");
    let name_ok = {
        let value = name.read();
        !value.trim().is_empty()
            && value.len() <= 15
            && value
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "=+.-_".contains(ch))
    };
    let port_ok = port
        .read()
        .parse::<u32>()
        .map(|value| value > 0 && value <= 65_535)
        .unwrap_or(false);
    let address_ok = {
        let value = address.read();
        !value.trim().is_empty() && value.contains('/')
    };
    let valid = name_ok && address_ok && port_ok && !*busy.read();

    let submit = EventHandler::new(move |_: ()| {
        if !valid {
            error.set(Some(
                i18n.tr("Check the interface name, address, and listen port"),
            ));
            return;
        }
        let mut payload = json!({
            "ConfigurationName": name.read().trim(),
            "Address": address.read().trim(),
            "ListenPort": port.read().trim(),
            "Protocol": protocol(),
            "PrivateKey": private_key.read().trim(),
        });
        if is_awg && *advanced.read() {
            if let Some(object) = payload.as_object_mut() {
                for (key, value) in [
                    ("Jc", jc()),
                    ("Jmin", jmin()),
                    ("Jmax", jmax()),
                    ("S1", s1()),
                    ("S2", s2()),
                    ("H1", h1()),
                    ("H2", h2()),
                    ("H3", h3()),
                    ("H4", h4()),
                ] {
                    object.insert(key.to_string(), Value::String(value));
                }
            }
        }
        let target = name.read().trim().to_string();
        let mut busy = busy;
        let mut error = error;
        let toasts = toasts;
        let api = api.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api.post(api::CONFIG_ADD, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        busy.set(false);
                        toasts.success(format!("Created {target}"));
                        navigator.replace(Route::Peers { id: target });
                    }
                    Err(message) => {
                        busy.set(false);
                        toasts.danger(message.clone());
                        error.set(Some(message));
                    }
                },
                Err(api_error) => {
                    busy.set(false);
                    let message = api_error.message();
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "ms-sm-auto d-flex mb-4 gap-2 flex-column",
                div { class: "mb-4 d-flex align-items-center justify-content-between",
                    h3 { class: "mb-0 text-body", {i18n.tr("New Configuration")} }
                }

                if let Some(message) = error() {
                    div { class: "alert alert-danger rounded-3", "{message}" }
                }

                form {
                    class: "text-body d-flex flex-column gap-3",
                    onsubmit: move |event| {
                        event.prevent_default();
                        submit.call(());
                    },
                    div { class: "card rounded-3 shadow",
                        div { class: "card-header", {i18n.tr("Protocol")} }
                        div { class: "card-body d-flex gap-2 protocolBtnGroup",
                            a {
                                role: "button",
                                class: if is_awg {
                                    "btn btn-primary wireguardBg border-0 opacity-30"
                                } else {
                                    "btn btn-primary wireguardBg border-0"
                                },
                                style: "flex-basis: 100%;",
                                onclick: move |_| protocol.set("wg".to_string()),
                                i {
                                    class: if is_awg { "bi bi-circle me-2" } else { "bi bi-check-circle-fill me-2" }
                                }
                                strong { "WireGuard" }
                            }
                            a {
                                role: "button",
                                class: if is_awg {
                                    "btn btn-primary amneziawgBg border-0"
                                } else {
                                    "btn btn-primary amneziawgBg border-0 opacity-30"
                                },
                                style: "flex-basis: 100%;",
                                onclick: move |_| protocol.set("awg".to_string()),
                                i {
                                    class: if is_awg { "bi bi-check-circle-fill me-2" } else { "bi bi-circle me-2" }
                                }
                                strong { "AmneziaWG" }
                            }
                        }
                    }

                    div { class: "card rounded-3 shadow",
                        div { class: "card-header", {i18n.tr("Configuration Name")} }
                        div { class: "card-body",
                            input {
                                class: if name.read().is_empty() {
                                    "form-control"
                                } else if name_ok {
                                    "form-control is-valid"
                                } else {
                                    "form-control is-invalid"
                                },
                                placeholder: "ex. wg1",
                                id: "ConfigurationName",
                                autocomplete: "off",
                                aria_label: "Configuration Name",
                                value: "{name}",
                                disabled: *busy.read(),
                                required: true,
                                oninput: move |event| name.set(event.value()),
                            }
                            div { class: "invalid-feedback",
                                {i18n.tr("Configuration name can only contain 15 lower/uppercase alphabet, numbers, underscore, equal sign, plus sign, period, and hyphen.")}
                            }
                        }
                    }

                    div { class: "card rounded-3 shadow",
                        div { class: "card-header", {i18n.tr("Listen Port")} }
                        div { class: "card-body",
                            input {
                                class: if port.read().is_empty() {
                                    "form-control"
                                } else if port_ok {
                                    "form-control is-valid"
                                } else {
                                    "form-control is-invalid"
                                },
                                r#type: "number",
                                placeholder: "0-65535",
                                id: "ListenPort",
                                autocomplete: "off",
                                aria_label: "Listen Port",
                                value: "{port}",
                                disabled: *busy.read(),
                                min: "1",
                                max: "65535",
                                required: true,
                                oninput: move |event| port.set(event.value()),
                            }
                            div { class: "invalid-feedback", {i18n.tr("Invalid port")} }
                        }
                    }

                    div { class: "card rounded-3 shadow",
                        div { class: "card-header",
                            {i18n.tr("Private Key")} " & " {i18n.tr("Public Key")}
                        }
                        div { class: "card-body", style: "font-family: var(--bs-font-monospace)",
                            div { class: "mb-2",
                                label { class: "text-muted fw-bold mb-1", r#for: "PrivateKey",
                                    small { {i18n.tr("Private Key")} }
                                }
                                div { class: "input-group",
                                    input {
                                        class: "form-control",
                                        id: "PrivateKey",
                                        autocomplete: "off",
                                        aria_label: "Private Key",
                                        value: "{private_key}",
                                        disabled: *busy.read(),
                                        oninput: move |event| update_private_key.call(event.value()),
                                    }
                                    button {
                                        class: "btn btn-outline-primary",
                                        r#type: "button",
                                        title: "Regenerate Private Key",
                                        aria_label: "Regenerate Private Key",
                                        disabled: *busy.read(),
                                        onclick: move |_| regenerate_keys.call(()),
                                        i { class: "bi bi-arrow-repeat" }
                                    }
                                }
                            }
                            div {
                                label { class: "text-muted fw-bold mb-1", r#for: "PublicKey",
                                    small { {i18n.tr("Public Key")} }
                                }
                                input {
                                    class: "form-control",
                                    id: "PublicKey",
                                    autocomplete: "off",
                                    aria_label: "Public Key",
                                    value: "{public_key}",
                                    disabled: true,
                                }
                            }
                        }
                    }

                    div { class: "card rounded-3 shadow",
                        div { class: "card-header d-flex align-items-center",
                            {i18n.tr("IP Address/CIDR")}
                            span { class: "badge rounded-pill text-bg-success ms-auto",
                                "{available_ip_count(&address.read())} Available IPs"
                            }
                        }
                        div { class: "card-body",
                            input {
                                class: if address.read().is_empty() {
                                    "form-control"
                                } else if address_ok {
                                    "form-control is-valid"
                                } else {
                                    "form-control is-invalid"
                                },
                                placeholder: "Ex: 10.0.0.1/24",
                                id: "Address",
                                autocomplete: "off",
                                aria_label: "IP Address/CIDR",
                                value: "{address}",
                                disabled: *busy.read(),
                                required: true,
                                oninput: move |event| address.set(event.value()),
                            }
                            div { class: "invalid-feedback", {i18n.tr("IP Address/CIDR is invalid")} }
                        }
                    }

                    if is_awg {
                        div {
                            class: if advanced() {
                                "card shadow rounded-3"
                            } else {
                                "card shadow rounded-pill"
                            },
                            div {
                                class: if advanced() {
                                    "card-header awg-header fw-bold d-flex justify-content-between align-items-center cursor-pointer"
                                } else {
                                    "card-header awg-header fw-bold d-flex justify-content-between align-items-center cursor-pointer rounded-3"
                                },
                                role: "button",
                                onclick: move |_| advanced.set(!advanced()),
                                {i18n.tr("AmneziaWG Parameters")}
                                i {
                                    class: if advanced() { "bi bi-chevron-up" } else { "bi bi-chevron-down" }
                                }
                            }
                            if advanced() {
                                div { class: "card-body",
                                    for (label , mut signal , description) in [
                                        ("Jc", jc, "Defines the number of junk packets to send before the handshake (1-128). Recommended range: 3-10."),
                                        ("Jmin", jmin, "Specifies the minimum size of the junk packet payload in bytes (0-1280)."),
                                        ("Jmax", jmax, "Specifies the maximum size of the junk packet payload in bytes (0-1280). Jmin must be less than Jmax."),
                                        ("S1", s1, "Defines how many bytes of junk data are placed before the actual WireGuard data in the handshake initiation (15-150)."),
                                        ("S2", s2, "Defines how many bytes of junk data are placed before the actual WireGuard data in the handshake response (15-150). S1 + 56 must not equal S2."),
                                        ("H1", h1, "Custom type for Handshake Initiation. Must be unique and between 5 and 2147483647."),
                                        ("H2", h2, "Custom type for Handshake Response. Must be unique and between 5 and 2147483647."),
                                        ("H3", h3, "Custom type for another WireGuard message. Must be unique and between 5 and 2147483647."),
                                        ("H4", h4, "Custom type for yet another WireGuard message. Must be unique and between 5 and 2147483647."),
                                    ] {
                                        div { class: "mb-3",
                                            label { class: "text-muted fw-bold mb-1", r#for: "{label}",
                                                small { "{label}" }
                                            }
                                            div { class: "form-text text-muted",
                                                small { "{description}" }
                                            }
                                            input {
                                                class: "form-control",
                                                r#type: "number",
                                                id: "{label}",
                                                placeholder: "{label}",
                                                autocomplete: "off",
                                                aria_label: "{label}",
                                                value: "{signal}",
                                                oninput: move |event| signal.set(event.value()),
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    button {
                        class: "btn btn-dark btn-brand rounded-3 px-3 py-2 shadow ms-auto",
                        r#type: "submit",
                        disabled: !valid,
                        if *busy.read() {
                            span { {i18n.tr("Saving...")} }
                            span {
                                class: "ms-2 spinner-border spinner-border-sm",
                                role: "status",
                            }
                        } else {
                            i { class: "bi bi-save-fill me-2" }
                            {i18n.tr("Save")}
                        }
                    }
                }
            }
        }
    }
}
