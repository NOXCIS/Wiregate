// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Dashboard settings: account, peer defaults, API keys, LDAP, email and the
//! database layer. Mirrors the sections of the original `/settings` view.

use std::sync::Arc;

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_client::ApiClient;

use crate::api;
use crate::auth::use_auth;
use crate::components::{
    Button, IconButton, Modal, PasswordField, SelectField, Spinner, TextArea, TextField, Toggle,
};
use crate::i18n::use_i18n;
use crate::router::Route;
use crate::toast::use_toasts;
use crate::use_services;

fn dash_string(config: &Value, section: &str, key: &str) -> String {
    api::string_at(config, &[section, key])
}

fn dash_bool(config: &Value, section: &str, key: &str) -> bool {
    api::bool_at(config, &[section, key])
}

async fn save_item(api: &ApiClient, section: &str, key: &str, value: Value) -> Result<(), String> {
    let envelope = api
        .post(
            api::UPDATE_DASHBOARD_ITEM,
            json!({ "section": section, "key": key, "value": value }),
        )
        .await
        .map_err(|error| error.message())?;
    api::envelope(envelope).map(|_| ())
}

#[component]
pub fn SettingsPage() -> Element {
    let auth = use_auth();
    let i18n = use_i18n();
    let mut tab = use_signal(|| "Dashboard".to_string());
    let dashboard = use_signal(|| Option::<Value>::None);
    let loading = use_signal(|| true);
    let error = use_signal(|| Option::<String>::None);
    let api = auth.api.clone();

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut dashboard = dashboard;
            let mut loading = loading;
            let mut error = error;
            match api.get(api::DASHBOARD_CONFIG).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => dashboard.set(Some(value)),
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loading.set(false);
        }
    });

    let api_refresh = api.clone();
    let reload = EventHandler::new(move |_: ()| {
        let mut dashboard = dashboard;
        let api = api_refresh.clone();
        spawn(async move {
            if let Ok(envelope) = api.get(api::DASHBOARD_CONFIG).await {
                if let Ok(value) = api::envelope(envelope) {
                    dashboard.set(Some(value));
                }
            }
        });
    });

    let current_tab = (tab)();
    let config = dashboard();

    rsx! {
        div { class: "mt-md-5 mt-3 text-body mb-3",
            div { class: "container-md d-flex flex-column gap-4",
                div {
                    ul { class: "nav nav-pills nav-justified align-items-center gap-2",
                        for (id, label) in [
                            ("Dashboard", i18n.tr("Dashboard Settings")),
                            ("Peers", i18n.tr("Peer Default Settings")),
                            ("WireGuardConfiguration", i18n.tr("Configuration Settings")),
                            ("Database", i18n.tr("Database Settings")),
                        ] {
                            li { class: "nav-item",
                                a {
                                    class: if current_tab == id { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                    role: "button",
                                    onclick: move |_| tab.set(id.to_string()),
                                    h6 { class: "my-2", "{label}" }
                                }
                            }
                        }
                    }
                    hr {}

                    if let Some(message) = (error)() {
                        div { class: "alert alert-danger d-flex align-items-center gap-2 rounded-3",
                            i { class: "bi bi-exclamation-triangle" }
                            span { "{message}" }
                        }
                    }

                    if *loading.read() {
                        div { class: "d-flex justify-content-center py-5",
                            Spinner { label: i18n.tr("Loading settings…") }
                        }
                    } else if let Some(config) = config {
                        match current_tab.as_str() {
                            "Dashboard" => rsx! {
                                div { class: "d-flex gap-3 flex-column",
                                    AppearanceSection {
                                        api: api.clone(),
                                        config: config.clone(),
                                        on_saved: reload,
                                    }
                                    DashboardIpCard {
                                        api: api.clone(),
                                        config: config.clone(),
                                    }
                                    div { class: "card rounded-3",
                                        div { class: "card-header",
                                            h6 { class: "my-2", {i18n.tr("Account Settings")} }
                                        }
                                        div { class: "card-body d-flex flex-column gap-3",
                                            AccountSection {
                                                api: api.clone(),
                                                config: config.clone(),
                                                on_saved: reload,
                                            }
                                        }
                                    }
                                    MfaCard { api: api.clone(), config: config.clone() }
                                    LdapSection {
                                        api: api.clone(),
                                        config: config.clone(),
                                        on_saved: reload,
                                    }
                                    ApiKeysSection {
                                        api: api.clone(),
                                        config: config.clone(),
                                        on_saved: reload,
                                    }
                                    EmailSection {
                                        api: api.clone(),
                                        config: config.clone(),
                                        on_saved: reload,
                                    }
                                }
                            },
                            "Peers" => rsx! {
                                div { class: "d-flex gap-3 flex-column",
                                    PeerDefaultsSection { api: api.clone(), config: config.clone() }
                                    div { class: "card rounded-3",
                                        div { class: "card-header",
                                            h6 { class: "my-2",
                                                i { class: "bi bi-ethernet me-2" }
                                                {i18n.tr("TCP Tunneling Default Settings")}
                                            }
                                        }
                                        div { class: "card-body",
                                            div { class: "alert alert-info mb-3",
                                                small {
                                                    i { class: "bi bi-info-circle me-1" }
                                                    {i18n.tr("TCP tunneling wraps WireGuard UDP traffic in TCP. Useful when UDP is blocked or unreliable. Configure TCP tunnel servers in the TCP Tunnel menu.")}
                                                }
                                            }
                                        }
                                    }
                                }
                            },
                            "WireGuardConfiguration" => rsx! {
                                ConfigSettingsSection {
                                    api: api.clone(),
                                    config: config.clone(),
                                }
                            },
                            "Database" => rsx! { DatabaseSection { api: api.clone() } },
                            _ => rsx! {},
                        }
                    } else {
                        div { class: "card rounded-3",
                            div { class: "card-body",
                                p { class: "text-muted mb-0",
                                    {i18n.tr("Sign in again to load the dashboard configuration.")}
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
fn AppearanceSection(api: Arc<ApiClient>, config: Value, on_saved: EventHandler<()>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let auth = use_auth();
    let services = use_services();
    let mut i18n_mut = i18n;
    let mut theme = use_signal(|| dash_string(&config, "Server", "dashboard_theme"));
    let language = use_signal(|| dash_string(&config, "Server", "dashboard_language"));
    let mut language_open = use_signal(|| false);

    let set_theme = {
        let api = api.clone();
        let auth = auth.clone();
        let services = services.clone();
        EventHandler::new(move |next: String| {
            let api = api.clone();
            let next_theme = next.clone();
            let mut auth = auth.clone();
            let services = services.clone();
            let toasts = toasts;
            theme.set(next.clone());
            auth.theme.set(next.clone());
            services.platform.set_theme(&next);
            spawn(async move {
                match save_item(
                    &api,
                    "Server",
                    "dashboard_theme",
                    Value::String(next_theme.clone()),
                )
                .await
                {
                    Ok(()) => {
                        toasts.success(i18n.tr("Theme updated"));
                        on_saved.call(());
                    }
                    Err(message) => toasts.danger(message),
                }
            });
        })
    };

    let set_language = {
        let api = api.clone();
        let auth = auth.clone();
        let services = services.clone();
        EventHandler::new(move |next: String| {
            let api = api.clone();
            let mut auth = auth.clone();
            let services = services.clone();
            let toasts = toasts;
            let mut language = language;
            spawn(async move {
                match api
                    .post(api::LOCALE_UPDATE, json!({ "lang_id": next.clone() }))
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            language.set(next.clone());
                            auth.language.set(next.clone());
                            services.platform.store_set("wiregate.language", &next);
                            i18n_mut.set_language(&next, true);
                            on_saved.call(());
                            toasts.success(i18n.tr("Language updated"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        })
    };

    let current_language = crate::i18n::LANGUAGES
        .iter()
        .find(|entry| entry.id == language())
        .map(|entry| entry.local_name)
        .unwrap_or("English");

    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                h6 { class: "my-2", {i18n.tr("Appearance")} }
            }
            div { class: "card-body",
                div { class: "row g-2",
                    div { class: "col-sm",
                        small { class: "text-muted mb-1 d-block",
                            strong { {i18n.tr("Theme")} }
                        }
                        div { class: "d-flex gap-1",
                            button {
                                id: "themeLightBtn",
                                class: if theme() == "light" { "btn bg-primary-subtle text-primary-emphasis flex-grow-1 active" } else { "btn bg-primary-subtle text-primary-emphasis flex-grow-1" },
                                r#type: "button",
                                aria_label: "Switch to light theme",
                                onclick: move |_| set_theme.call("light".to_string()),
                                i { class: "bi bi-sun-fill me-2" }
                                {i18n.tr("Light")}
                            }
                            button {
                                id: "themeDarkBtn",
                                class: if theme() == "dark" { "btn bg-primary-subtle text-primary-emphasis flex-grow-1 active" } else { "btn bg-primary-subtle text-primary-emphasis flex-grow-1" },
                                r#type: "button",
                                aria_label: "Switch to dark theme",
                                onclick: move |_| set_theme.call("dark".to_string()),
                                i { class: "bi bi-moon-fill me-2" }
                                {i18n.tr("Dark")}
                            }
                        }
                    }
                    div { class: "col-sm",
                        small { class: "text-muted d-block mb-1",
                            strong { {i18n.tr("Language")} }
                        }
                        div { class: "dropdown w-100",
                            button {
                                id: "languageDropdownBtn",
                                class: "btn bg-primary-subtle text-primary-emphasis w-100 rounded-3 d-flex align-items-center",
                                r#type: "button",
                                aria_label: "Select language",
                                onclick: move |_| language_open.set(!language_open()),
                                span { "{current_language}" }
                                i { class: "bi bi-chevron-down ms-auto" }
                            }
                            if language_open() {
                                ul { class: "dropdown-menu rounded-3 shadow show w-100",
                                    for entry in crate::i18n::LANGUAGES.iter() {
                                        li { key: "{entry.id}",
                                            a {
                                                class: "dropdown-item d-flex align-items-center",
                                                role: "button",
                                                onclick: {
                                                    let id = entry.id.to_string();
                                                    move |_| {
                                                        language_open.set(false);
                                                        set_language.call(id.clone());
                                                    }
                                                },
                                                p { class: "me-auto mb-0",
                                                    "{entry.local_name}"
                                                    small { class: "d-block", style: "font-size: 0.8rem",
                                                        "{entry.name}"
                                                    }
                                                }
                                                if language() == entry.id {
                                                    i { class: "bi bi-check text-primary fs-5" }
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
fn DashboardIpCard(api: Arc<ApiClient>, config: Value) -> Element {
    let i18n = use_i18n();
    let ip = use_signal(|| dash_string(&config, "Server", "app_ip"));
    let port = use_signal(|| dash_string(&config, "Server", "app_port"));
    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                h6 { class: "my-2", {i18n.tr("Dashboard IP Address & Listen Port")} }
            }
            div { class: "card-body",
                div { class: "row g-2",
                    div { class: "col-sm",
                        AutoSaveField {
                            api: api.clone(),
                            section: "Server".to_string(),
                            field: "app_ip".to_string(),
                            title: i18n.tr("IP Address / Hostname"),
                            value: ip,
                        }
                    }
                    div { class: "col-sm",
                        AutoSaveField {
                            api: api.clone(),
                            section: "Server".to_string(),
                            field: "app_port".to_string(),
                            title: i18n.tr("Listen Port"),
                            value: port,
                            kind: "number".to_string(),
                        }
                    }
                }
                div {
                    class: "px-2 py-1 text-warning-emphasis bg-warning-subtle border border-warning-subtle rounded-2 d-inline-block mb-2 mt-2",
                    small {
                        i { class: "bi bi-exclamation-triangle-fill me-2" }
                        {i18n.tr("Manual restart of WireGate is needed to apply changes on IP Address and Listen Port")}
                    }
                }
            }
        }
    }
}

#[component]
fn AutoSaveField(
    api: Arc<ApiClient>,
    section: String,
    field: String,
    title: String,
    value: Signal<String>,
    #[props(default = "text".to_string())] kind: String,
    #[props(default = None)] warning: Option<String>,
) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut value = value;
    let status = use_signal(|| Option::<(bool, String)>::None);
    let saving = use_signal(|| false);
    let id = format!("input_{section}_{field}");
    let section_save = section.clone();
    let field_save = field.clone();
    let api_save = api.clone();
    let save = move || {
        let api = api_save.clone();
        let section = section_save.clone();
        let field = field_save.clone();
        let next = (value)();
        let mut status = status;
        let mut saving = saving;
        let toasts = toasts;
        saving.set(true);
        spawn(async move {
            match save_item(&api, &section, &field, Value::String(next)).await {
                Ok(()) => {
                    status.set(Some((true, i18n.tr("Saved"))));
                    toasts.success(i18n.tr("Setting saved"));
                }
                Err(message) => {
                    status.set(Some((false, message.clone())));
                    toasts.danger(message);
                }
            }
            saving.set(false);
        });
    };

    rsx! {
        div { class: "form-group mb-2",
            label { class: "text-muted mb-1", r#for: "{id}",
                strong { small { "{title}" } }
            }
            input {
                class: if let Some((ok, _)) = (status)() {
                    if ok { "form-control is-valid" } else { "form-control is-invalid" }
                } else {
                    "form-control"
                },
                id: "{id}",
                r#type: "{kind}",
                value: "{value}",
                disabled: saving(),
                oninput: move |event| value.set(event.value()),
                onblur: move |_| save(),
            }
            if let Some((ok, message)) = (status)() {
                div {
                    class: if ok { "valid-feedback d-block" } else { "invalid-feedback d-block" },
                    "{message}"
                }
            }
            if let Some(text) = warning {
                div {
                    class: "px-2 py-1 text-warning-emphasis bg-warning-subtle border border-warning-subtle rounded-2 d-inline-block mt-1",
                    small {
                        i { class: "bi bi-exclamation-triangle-fill me-2" }
                        "{text}"
                    }
                }
            }
        }
    }
}

#[component]
fn PeerDefaultsSection(api: Arc<ApiClient>, config: Value) -> Element {
    let i18n = use_i18n();
    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                h6 { class: "my-2", {i18n.tr("Peer Default Settings")} }
            }
            div { class: "card-body",
                AutoSaveField {
                    api: api.clone(),
                    section: "Peers".to_string(),
                    field: "peer_global_dns".to_string(),
                    title: i18n.tr("DNS"),
                    value: Signal::new(dash_string(&config, "Peers", "peer_global_dns")),
                }
                AutoSaveField {
                    api: api.clone(),
                    section: "Peers".to_string(),
                    field: "peer_endpoint_allowed_ip".to_string(),
                    title: i18n.tr("Endpoint Allowed IPs"),
                    value: Signal::new(dash_string(&config, "Peers", "peer_endpoint_allowed_ip")),
                }
                AutoSaveField {
                    api: api.clone(),
                    section: "Peers".to_string(),
                    field: "peer_mtu".to_string(),
                    title: i18n.tr("MTU"),
                    value: Signal::new(dash_string(&config, "Peers", "peer_mtu")),
                }
                AutoSaveField {
                    api: api.clone(),
                    section: "Peers".to_string(),
                    field: "peer_keep_alive".to_string(),
                    title: i18n.tr("Persistent Keepalive"),
                    value: Signal::new(dash_string(&config, "Peers", "peer_keep_alive")),
                }
                AutoSaveField {
                    api: api.clone(),
                    section: "Peers".to_string(),
                    field: "remote_endpoint".to_string(),
                    title: i18n.tr("Peer Remote Endpoint"),
                    value: Signal::new(dash_string(&config, "Peers", "remote_endpoint")),
                    warning: Some(i18n.tr("This will be changed globally, and will be apply to all peer's QR code and configuration file.")),
                }
            }
        }
    }
}

#[component]
fn ConfigSettingsSection(api: Arc<ApiClient>, config: Value) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut path = use_signal(|| dash_string(&config, "Server", "wg_conf_path"));
    let path_status = use_signal(|| Option::<(bool, String)>::None);
    let saving_path = use_signal(|| false);
    let mut configurations = use_signal(Vec::<String>::new);
    let autostart = use_signal(|| {
        dash_string(&config, "WireGuardConfiguration", "autostart")
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
    });
    let autostart_busy = use_signal(|| false);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            if let Ok(envelope) = api.get(api::CONFIGURATIONS).await {
                if let Ok(data) = api::envelope(envelope) {
                    let mut names = Vec::new();
                    for item in api::arr(&data) {
                        let name = api::string_at(&item, &["Name"]);
                        if !name.is_empty() {
                            names.push(name);
                        }
                    }
                    configurations.set(names);
                }
            }
        }
    });

    let save_path = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let next = (path)();
            let mut saving_path = saving_path;
            let mut path_status = path_status;
            let toasts = toasts;
            saving_path.set(true);
            spawn(async move {
                match save_item(&api, "Server", "wg_conf_path", Value::String(next)).await {
                    Ok(()) => {
                        path_status.set(Some((true, i18n.tr("Saved"))));
                        toasts.success(i18n.tr("WireGuard configuration path saved"));
                    }
                    Err(message) => {
                        path_status.set(Some((false, message.clone())));
                        toasts.danger(message);
                    }
                }
                saving_path.set(false);
            });
        }
    };

    let toggle_autostart = {
        let api = api.clone();
        EventHandler::new(move |name: String| {
            let api = api.clone();
            let mut autostart = autostart;
            let mut autostart_busy = autostart_busy;
            let toasts = toasts;
            let mut selected = autostart();
            if let Some(index) = selected.iter().position(|item| item == &name) {
                selected.remove(index);
            } else {
                selected.push(name);
            }
            selected.sort();
            autostart.set(selected.clone());
            let value = selected.join(", ");
            autostart_busy.set(true);
            spawn(async move {
                match save_item(
                    &api,
                    "WireGuardConfiguration",
                    "autostart",
                    Value::String(value),
                )
                .await
                {
                    Ok(()) => toasts.success(i18n.tr("Start up configurations saved")),
                    Err(message) => toasts.danger(message),
                }
                autostart_busy.set(false);
            });
        })
    };

    rsx! {
        div { class: "d-flex gap-3 flex-column",
            div { class: "card rounded-3",
                div { class: "card-header",
                    h6 { class: "my-2", {i18n.tr("Path")} }
                }
                div { class: "card-body",
                    div { class: "form-group",
                        label { class: "text-muted mb-1", r#for: "wg_conf_path",
                            strong { small { {i18n.tr("Configurations Directory")} } }
                        }
                        div { class: "d-flex gap-2 align-items-start",
                            div { class: "flex-grow-1",
                                input {
                                    class: if let Some((ok, _)) = (path_status)() {
                                        if ok { "form-control rounded-3 is-valid" } else { "form-control rounded-3 is-invalid" }
                                    } else {
                                        "form-control rounded-3"
                                    },
                                    id: "wg_conf_path",
                                    r#type: "text",
                                    value: "{path}",
                                    disabled: saving_path(),
                                    oninput: move |event| path.set(event.value()),
                                }
                                if let Some((ok, message)) = (path_status)() {
                                    div {
                                        class: if ok { "valid-feedback d-block fw-bold" } else { "invalid-feedback d-block fw-bold" },
                                        "{message}"
                                    }
                                }
                            }
                            button {
                                class: "ms-auto btn rounded-3 border-success-subtle bg-success-subtle text-success-emphasis",
                                r#type: "button",
                                disabled: saving_path(),
                                onclick: save_path,
                                if saving_path() {
                                    span { class: "spinner-border spinner-border-sm" }
                                } else {
                                    i { class: "bi bi-save2-fill" }
                                }
                            }
                        }
                        div {
                            class: "px-2 py-1 text-warning-emphasis bg-warning-subtle border border-warning-subtle rounded-2 d-inline-block mt-1 mb-2",
                            small {
                                i { class: "bi bi-exclamation-triangle-fill me-2" }
                                {i18n.tr("Remember to remove / at the end of your path. e.g /etc/wireguard")}
                            }
                        }
                    }
                }
            }

            div { class: "card rounded-3",
                div { class: "card-header",
                    h6 { class: "my-2", {i18n.tr("Toggle When Start Up")} }
                }
                div { class: "card-body d-flex gap-2",
                    if configurations().is_empty() {
                        small { class: "text-muted", {i18n.tr("No configurations found")} }
                    } else {
                        div { class: "list-group w-100",
                            for name in configurations() {
                                button {
                                    key: "{name}",
                                    class: "list-group-item list-group-item-action py-2 w-100 d-flex align-items-center",
                                    r#type: "button",
                                    disabled: autostart_busy(),
                                    onclick: {
                                        let name = name.clone();
                                        move |_| toggle_autostart.call(name.clone())
                                    },
                                    samp { "{name}" }
                                    if autostart().contains(&name) {
                                        i { class: "ms-auto bi bi-check-circle-fill" }
                                    } else {
                                        i { class: "ms-auto bi bi-circle" }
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
fn MfaCard(api: Arc<ApiClient>, config: Value) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let navigator = navigator();
    let enabled = dash_bool(&config, "Account", "enable_totp");
    let verified = dash_bool(&config, "Account", "totp_verified");
    let busy = use_signal(|| false);
    let label = if enabled {
        i18n.tr("Enabled")
    } else {
        i18n.tr("Disabled")
    };
    let button_label = if enabled {
        if verified {
            i18n.tr("Reset MFA")
        } else {
            i18n.tr("Setup MFA")
        }
    } else {
        i18n.tr("Setup MFA")
    };

    let onclick = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let mut busy = busy;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                if enabled {
                    match api.get(api::RESET_MFA).await {
                        Ok(envelope) => match api::envelope(envelope) {
                            Ok(_) => {
                                toasts.success(i18n.tr("MFA reset"));
                                busy.set(false);
                                navigator.push(Route::TotpSetup {});
                            }
                            Err(message) => {
                                toasts.danger(message);
                                busy.set(false);
                            }
                        },
                        Err(api_error) => {
                            toasts.danger(api_error.message());
                            busy.set(false);
                        }
                    }
                } else {
                    busy.set(false);
                    navigator.push(Route::TotpSetup {});
                }
            });
        }
    };

    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                h6 { class: "my-2", {i18n.tr("Multi-Factor Authentication (MFA)")} }
            }
            div { class: "card-body",
                div { class: "d-flex align-items-center",
                    div { class: "form-check form-switch",
                        input {
                            class: "form-check-input",
                            r#type: "checkbox",
                            role: "switch",
                            id: "allowMFAKeysSwitch",
                            checked: enabled,
                            disabled: true,
                        }
                        label { r#for: "allowMFAKeysSwitch", "{label}" }
                    }
                    button {
                        id: "mfaToggleBtn",
                        class: "btn bg-warning-subtle text-warning-emphasis border-1 border-warning-subtle ms-auto rounded-3 shadow-sm",
                        r#type: "button",
                        disabled: busy(),
                        onclick,
                        i { class: "bi bi-shield-lock-fill me-2" }
                        "{button_label}"
                    }
                }
            }
        }
    }
}

#[component]
fn AccountSection(api: Arc<ApiClient>, config: Value, on_saved: EventHandler<()>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut username = use_signal(|| dash_string(&config, "Account", "username"));
    let mut current = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut repeat = use_signal(String::new);
    let saving = use_signal(|| false);
    let changing = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);

    let mut save_username = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let value = username.read().trim().to_string();
            if value.is_empty() {
                error.set(Some(i18n.tr("Username cannot be empty")));
                return;
            }
            let mut saving = saving;
            let mut error = error;
            let toasts = toasts;
            saving.set(true);
            spawn(async move {
                match save_item(&api, "Account", "username", Value::String(value)).await {
                    Ok(()) => {
                        toasts.success(i18n.tr("Username updated"));
                        on_saved.call(());
                    }
                    Err(message) => {
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                }
                saving.set(false);
            });
        }
    };

    let change_password = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let previous = (current)();
            let next = (new_password)();
            let repeated = (repeat)();
            if next.is_empty() {
                error.set(Some(i18n.tr("Enter a new password")));
                return;
            }
            if next != repeated {
                error.set(Some(i18n.tr("New passwords do not match")));
                return;
            }
            let mut changing = changing;
            let mut error = error;
            let toasts = toasts;
            changing.set(true);
            spawn(async move {
                let result = api
                    .post(
                        api::UPDATE_DASHBOARD_ITEM,
                        json!({
                            "section": "Account",
                            "key": "password",
                            "value": {
                                "currentPassword": previous,
                                "newPassword": next,
                                "repeatNewPassword": repeated,
                            },
                        }),
                    )
                    .await;
                match result {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Password changed"));
                            current.set(String::new());
                            new_password.set(String::new());
                            repeat.set(String::new());
                            error.set(None);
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
                changing.set(false);
            });
        }
    };

    rsx! {
        div { class: "d-flex flex-column gap-3",
            if let Some(message) = (error)() {
                div { class: "alert alert-danger mb-0", "{message}" }
            }
            div { class: "form-group mb-2",
                label { class: "text-muted mb-1", r#for: "settingsUsername",
                    strong { small { {i18n.tr("Username")} } }
                }
                div { class: "input-group",
                    input {
                        class: "form-control",
                        id: "settingsUsername",
                        r#type: "text",
                        autocomplete: "username",
                        value: "{username}",
                        disabled: saving(),
                        oninput: move |event| username.set(event.value()),
                        onblur: move |_| save_username(()),
                    }
                    if saving() {
                        span { class: "input-group-text",
                            span { class: "spinner-border spinner-border-sm" }
                        }
                    }
                }
            }
            hr { class: "my-0" }
            form { class: "d-flex flex-column gap-2",
                div { class: "row g-2",
                    div { class: "col-sm",
                        div { class: "form-group",
                            label { class: "text-muted mb-1", r#for: "currentPassword",
                                strong { small { {i18n.tr("Current Password")} } }
                            }
                            input {
                                class: "form-control",
                                id: "currentPassword",
                                r#type: "password",
                                autocomplete: "current-password",
                                value: "{current}",
                                oninput: move |event| current.set(event.value()),
                            }
                        }
                    }
                    div { class: "col-sm",
                        div { class: "form-group",
                            label { class: "text-muted mb-1", r#for: "newPassword",
                                strong { small { {i18n.tr("New Password")} } }
                            }
                            input {
                                class: "form-control",
                                id: "newPassword",
                                r#type: "password",
                                autocomplete: "new-password",
                                value: "{new_password}",
                                oninput: move |event| new_password.set(event.value()),
                            }
                        }
                    }
                    div { class: "col-sm",
                        div { class: "form-group",
                            label { class: "text-muted mb-1", r#for: "repeatNewPassword",
                                strong { small { {i18n.tr("Repeat New Password")} } }
                            }
                            input {
                                class: "form-control",
                                id: "repeatNewPassword",
                                r#type: "password",
                                autocomplete: "new-password",
                                value: "{repeat}",
                                oninput: move |event| repeat.set(event.value()),
                            }
                        }
                    }
                }
                button {
                    id: "updatePasswordBtn",
                    class: "ms-auto btn bg-success-subtle text-success-emphasis border-1 border-success-subtle rounded-3 shadow-sm",
                    r#type: "button",
                    disabled: changing()
                        || current().is_empty()
                        || new_password().is_empty()
                        || repeat().is_empty(),
                    onclick: change_password,
                    if changing() {
                        span { class: "spinner-border spinner-border-sm me-2" }
                    } else {
                        i { class: "bi bi-save2-fill me-2" }
                    }
                    {i18n.tr("Update Password")}
                }
            }
        }
    }
}

#[component]
fn ApiKeysSection(api: Arc<ApiClient>, config: Value, on_saved: EventHandler<()>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let enabled = use_signal(|| dash_bool(&config, "Server", "dashboard_api_key"));
    let mut keys = use_signal(Vec::<Value>::new);
    let loading = use_signal(|| true);
    let error = use_signal(|| Option::<String>::None);
    let mut create_open = use_signal(|| false);
    let never_expire = use_signal(|| false);
    let mut expires = use_signal(String::new);
    let busy = use_signal(|| false);
    let mut fresh_key = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut keys = keys;
            let mut loading = loading;
            let mut error = error;
            match api.get(api::API_KEYS).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => keys.set(api::arr(&value)),
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loading.set(false);
        }
    });

    let create = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let payload = json!({
                "neverExpire": (never_expire)(),
                "ExpiredAt": (expires)(),
            });
            let mut busy = busy;
            let mut error = error;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::API_KEY_NEW, payload).await {
                    Ok(envelope) => {
                        let raw_key = envelope.message.clone();
                        match api::envelope(envelope) {
                            Ok(value) => {
                                keys.set(api::arr(&value));
                                if let Some(key) = raw_key.filter(|key| !key.is_empty()) {
                                    fresh_key.set(Some(key));
                                }
                                create_open.set(false);
                                expires.set(String::new());
                                toasts.success(i18n.tr("API key created"));
                            }
                            Err(message) => {
                                error.set(Some(message.clone()));
                                toasts.danger(message);
                            }
                        }
                    }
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

    let delete = {
        let api = api.clone();
        EventHandler::new(move |key: String| {
            let api = api.clone();
            let toasts = toasts;
            spawn(async move {
                match api.post(api::API_KEY_DELETE, json!({ "Key": key })).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            keys.set(api::arr(&value));
                            toasts.success(i18n.tr("API key revoked"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        })
    };

    let toggle_enabled = {
        let api = api.clone();
        move |event: FormEvent| {
            let api = api.clone();
            let next = event.checked();
            let mut enabled = enabled;
            let toasts = toasts;
            enabled.set(next);
            spawn(async move {
                match save_item(&api, "Server", "dashboard_api_key", Value::Bool(next)).await {
                    Ok(()) => {
                        on_saved.call(());
                        toasts.success(if next {
                            i18n.tr("API keys enabled")
                        } else {
                            i18n.tr("API keys disabled")
                        });
                    }
                    Err(message) => {
                        enabled.set(!next);
                        toasts.danger(message);
                    }
                }
            });
        }
    };

    rsx! {
        div { class: "card rounded-3",
            div {
                class: if enabled() {
                    "card-header d-flex align-items-center"
                } else {
                    "card-header d-flex align-items-center border-bottom-0 rounded-3"
                },
                h6 { class: "my-2", {i18n.tr("API Keys")} }
                div { class: "form-check form-switch ms-auto",
                    input {
                        class: "form-check-input",
                        r#type: "checkbox",
                        role: "switch",
                        id: "allowAPIKeysSwitch",
                        checked: enabled(),
                        onchange: toggle_enabled,
                    }
                    label { class: "form-check-label", r#for: "allowAPIKeysSwitch",
                        if enabled() {
                            {i18n.tr("Enabled")}
                        } else {
                            {i18n.tr("Disabled")}
                        }
                    }
                }
            }
            if enabled() {
                div { class: "card-body position-relative d-flex flex-column gap-2",
                    div { class: "d-flex align-items-center",
                        button {
                            id: "newApiKeyBtn",
                            class: "btn bg-primary-subtle text-primary-emphasis border-1 border-primary-subtle rounded-3 shadow-sm",
                            r#type: "button",
                            aria_label: "Create new API key",
                            onclick: move |_| create_open.set(true),
                            i { class: "bi bi-plus-circle-fill me-2" }
                            {i18n.tr("API Key")}
                        }
                        if let Some(key) = (fresh_key)() {
                            small { class: "text-success ms-auto text-truncate",
                                style: "max-width: 50%;",
                                "{key}"
                            }
                        }
                    }

                    if let Some(message) = (error)() {
                        div { class: "alert alert-warning mb-0", "{message}" }
                    }
                    if let Some(key) = (fresh_key)() {
                        div { class: "alert alert-success",
                            strong { {i18n.tr("Copy this key now — it will not be shown again.")} }
                            code { class: "d-block text-break", "{key}" }
                        }
                    }
                    if *loading.read() {
                        Spinner {}
                    } else if (keys)().is_empty() {
                        div { class: "card",
                            div { class: "card-body d-flex align-items-center justify-content-center text-muted",
                                style: "min-height: 150px;",
                                small { {i18n.tr("No API keys")} }
                            }
                        }
                    } else {
                        div { class: "table-responsive",
                            table { class: "table align-middle mb-0",
                                thead {
                                    tr {
                                        th { {i18n.tr("Key")} }
                                        th { {i18n.tr("Created")} }
                                        th { {i18n.tr("Expires")} }
                                        th { class: "text-end", {i18n.tr("Actions")} }
                                    }
                                }
                                tbody {
                                    for key in (keys)().iter() {
                                        tr {
                                            td { code { class: "text-break", {api::string_at(key, &["Key"])} } }
                                            td { {crate::util::friendly_date(&api::string_at(key, &["CreatedAt"]))} }
                                            td {
                                                {
                                                    let expired = api::string_at(key, &["ExpiredAt"]);
                                                    if expired.is_empty() { i18n.tr("Never") } else { crate::util::friendly_date(&expired) }
                                                }
                                            }
                                            td { class: "text-end",
                                                IconButton {
                                                    icon: "trash".to_string(),
                                                    variant: "danger".to_string(),
                                                    title: i18n.tr("Revoke"),
                                                    onclick: {
                                                        let identifier = api::string_at(key, &["Key"]);
                                                        move |_| delete.call(identifier.clone())
                                                    },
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

        Modal { title: i18n.tr("Create API key"), open: create_open,
            div { class: "stack",
                Toggle {
                    label: i18n.tr("Never expire"),
                    checked: never_expire,
                }
                if !never_expire() {
                    TextField {
                        label: i18n.tr("Expires at"),
                        value: expires,
                        kind: "date".to_string(),
                    }
                }
                div { class: "modal-actions",
                    Button { variant: "secondary".to_string(), onclick: move |_| create_open.set(false), {i18n.tr("Cancel")} }
                    Button { variant: "primary".to_string(), loading: busy(), onclick: create, {i18n.tr("Create")} }
                }
            }
        }
    }
}

#[component]
fn LdapSection(api: Arc<ApiClient>, config: Value, on_saved: EventHandler<()>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut enabled = use_signal(|| dash_bool(&config, "LDAP", "enabled"));
    let use_ssl = use_signal(|| dash_bool(&config, "LDAP", "use_ssl"));
    let require_group = use_signal(|| dash_bool(&config, "LDAP", "require_group"));
    let server = use_signal(|| dash_string(&config, "LDAP", "server"));
    let port = use_signal(|| dash_string(&config, "LDAP", "port"));
    let domain = use_signal(|| dash_string(&config, "LDAP", "domain"));
    let bind_dn = use_signal(|| dash_string(&config, "LDAP", "bind_dn"));
    let bind_password = use_signal(|| dash_string(&config, "LDAP", "bind_password"));
    let search_base = use_signal(|| dash_string(&config, "LDAP", "search_base"));
    let search_filter = use_signal(|| dash_string(&config, "LDAP", "search_filter"));
    let group_dn = use_signal(|| dash_string(&config, "LDAP", "group_dn"));
    let attr_username = use_signal(|| dash_string(&config, "LDAP", "attr_username"));
    let attr_email = use_signal(|| dash_string(&config, "LDAP", "attr_email"));
    let attr_first = use_signal(|| dash_string(&config, "LDAP", "attr_firstname"));
    let attr_last = use_signal(|| dash_string(&config, "LDAP", "attr_lastname"));
    let busy = use_signal(|| false);
    let testing = use_signal(|| false);
    let status = use_signal(|| Option::<(bool, String)>::None);

    let payload = move || {
        json!({
            "enabled": (enabled)(),
            "server": (server)(),
            "port": (port)(),
            "use_ssl": (use_ssl)(),
            "domain": (domain)(),
            "bind_dn": (bind_dn)(),
            "bind_password": (bind_password)(),
            "search_base": (search_base)(),
            "search_filter": (search_filter)(),
            "require_group": (require_group)(),
            "group_dn": (group_dn)(),
            "attr_username": (attr_username)(),
            "attr_email": (attr_email)(),
            "attr_firstname": (attr_first)(),
            "attr_lastname": (attr_last)(),
        })
    };

    let save = {
        let api = api.clone();
        let payload = payload.clone();
        move |_| {
            let api = api.clone();
            let body = payload();
            let mut busy = busy;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::LDAP_SAVE, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            on_saved.call(());
                            toasts.success(i18n.tr("LDAP settings saved"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(false);
            });
        }
    };

    let test = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = payload();
            let mut testing = testing;
            let mut status = status;
            testing.set(true);
            spawn(async move {
                match api.post(api::LDAP_TEST, body).await {
                    Ok(envelope) => {
                        let message = envelope
                            .message
                            .clone()
                            .or(envelope.error.clone())
                            .unwrap_or_else(|| {
                                if envelope.status {
                                    i18n.tr("Connection successful")
                                } else {
                                    i18n.tr("Connection failed")
                                }
                            });
                        status.set(Some((envelope.status, message)));
                    }
                    Err(api_error) => status.set(Some((false, api_error.message()))),
                }
                testing.set(false);
            });
        }
    };

    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                h6 { class: "my-2", {i18n.tr("LDAP Settings")} }
            }
            div { class: "card-body",
                form { autocomplete: "off",
                    div { class: "form-check form-switch mb-3",
                        input {
                            class: "form-check-input",
                            r#type: "checkbox",
                            id: "ldapEnabled",
                            checked: enabled(),
                            onchange: move |event| enabled.set(event.checked()),
                        }
                        label { class: "form-check-label", r#for: "ldapEnabled",
                            {i18n.tr("Enable LDAP Authentication")}
                        }
                    }
                    if enabled() {
                        div { class: "d-flex flex-column gap-3",
                            if let Some((ok, message)) = (status)() {
                                div {
                                    class: if ok { "alert alert-success mb-0" } else { "alert alert-danger mb-0" },
                                    "{message}"
                                }
                            }
                            div { class: "row g-3",
                                div { class: "col-md-8",
                                    TextField { label: i18n.tr("LDAP Server"), value: server, placeholder: "ldap.example.com".to_string(), autocomplete: "url".to_string() }
                                }
                                div { class: "col-md-4",
                                    TextField { label: i18n.tr("Port"), value: port, kind: "number".to_string(), placeholder: "389".to_string() }
                                }
                                div { class: "col-12",
                                    Toggle { label: i18n.tr("Use SSL/LDAPS"), checked: use_ssl }
                                }
                                div { class: "col-12",
                                    TextField { label: i18n.tr("Domain"), value: domain, placeholder: "example.com".to_string() }
                                }
                                div { class: "col-12",
                                    TextField { label: i18n.tr("Bind DN"), value: bind_dn, placeholder: "CN=Service Account,OU=Users,DC=example,DC=com".to_string() }
                                }
                                div { class: "col-12",
                                    PasswordField { label: i18n.tr("Bind Password"), value: bind_password, autocomplete: "off".to_string() }
                                }
                                div { class: "col-12",
                                    TextField { label: i18n.tr("Search Base"), value: search_base, placeholder: "DC=example,DC=com".to_string() }
                                }
                                div { class: "col-12",
                                    TextField { label: i18n.tr("Username Attribute"), value: attr_username, placeholder: "sAMAccountName".to_string() }
                                }
                                div { class: "col-12",
                                    TextField { label: i18n.tr("Search Filter"), value: search_filter, placeholder: "(sAMAccountName=%s)".to_string() }
                                }
                                div { class: "col-12",
                                    Toggle { label: i18n.tr("Require Group Membership"), checked: require_group }
                                }
                                if require_group() {
                                    div { class: "col-12",
                                        TextField { label: i18n.tr("Group DN"), value: group_dn, placeholder: "CN=WireGate Users,OU=Groups,DC=example,DC=com".to_string() }
                                    }
                                }
                                div { class: "col-12 d-flex gap-2",
                                    button {
                                        id: "testLdapConnectionBtn",
                                        class: "btn btn-secondary",
                                        r#type: "button",
                                        disabled: testing(),
                                        aria_label: "Test LDAP connection",
                                        onclick: test,
                                        if testing() { {i18n.tr("Testing...")} } else { {i18n.tr("Test Connection")} }
                                    }
                                    button {
                                        id: "saveLdapSettingsBtn",
                                        class: "btn btn-primary",
                                        r#type: "button",
                                        disabled: busy(),
                                        aria_label: "Save LDAP settings",
                                        onclick: save,
                                        if busy() { {i18n.tr("Saving...")} } else { {i18n.tr("Save Settings")} }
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
fn EmailSection(api: Arc<ApiClient>, config: Value, on_saved: EventHandler<()>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let server = use_signal(|| dash_string(&config, "Email", "server"));
    let port = use_signal(|| dash_string(&config, "Email", "port"));
    let encryption = use_signal(|| dash_string(&config, "Email", "encryption"));
    let username = use_signal(|| dash_string(&config, "Email", "username"));
    let password = use_signal(|| dash_string(&config, "Email", "email_password"));
    let from = use_signal(|| dash_string(&config, "Email", "send_from"));
    let mut template = use_signal(|| dash_string(&config, "Email", "email_template"));
    let ready = use_signal(|| false);
    let busy = use_signal(|| false);
    let mut send_open = use_signal(|| false);
    let mut receiver = use_signal(String::new);
    let subject = use_signal(|| i18n.tr("WireGate test email"));
    let body = use_signal(|| i18n.tr("SMTP delivery from WireGate is working."));
    let sending = use_signal(|| false);

    let api_ready = api.clone();
    use_future(move || {
        let api = api_ready.clone();
        async move {
            let mut ready = ready;
            ready.set(
                api.get(api::EMAIL_READY)
                    .await
                    .map(|envelope| envelope.status)
                    .unwrap_or(false),
            );
        }
    });

    let save = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let entries = vec![
                ("server", Value::String((server)())),
                ("port", Value::String((port)())),
                ("encryption", Value::String((encryption)())),
                ("username", Value::String((username)())),
                ("email_password", Value::String((password)())),
                ("send_from", Value::String((from)())),
                ("email_template", Value::String((template)())),
            ];
            let mut busy = busy;
            let mut ready = ready;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                let mut failure = None;
                for (key, value) in entries {
                    if let Err(message) = save_item(&api, "Email", key, value).await {
                        failure = Some(message);
                        break;
                    }
                }
                match failure {
                    Some(message) => toasts.danger(message),
                    None => {
                        ready.set(
                            api.get(api::EMAIL_READY)
                                .await
                                .map(|envelope| envelope.status)
                                .unwrap_or(false),
                        );
                        on_saved.call(());
                        toasts.success(i18n.tr("Email settings saved"));
                    }
                }
                busy.set(false);
            });
        }
    };

    let send = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let payload = json!({
                "Receiver": (receiver)(),
                "Subject": (subject)(),
                "Body": (body)(),
                "IncludeAttachment": false,
            });
            let mut sending = sending;
            let toasts = toasts;
            sending.set(true);
            spawn(async move {
                match api.post(api::EMAIL_SEND, payload).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            send_open.set(false);
                            toasts.success(i18n.tr("Test email sent"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                sending.set(false);
            });
        }
    };

    let mut email_open = use_signal(|| true);

    rsx! {
        div { class: "card rounded-3",
            div { class: "card-header",
                div { class: "d-flex justify-content-between align-items-center",
                    h6 { class: "my-2", {i18n.tr("Email Settings")} }
                    button {
                        class: "btn btn-link p-0 text-body",
                        r#type: "button",
                        aria_expanded: email_open(),
                        onclick: move |_| email_open.set(!email_open()),
                        i {
                            class: if email_open() { "bi bi-chevron-down" } else { "bi bi-chevron-right" }
                        }
                    }
                }
            }
            if email_open() {
                div { class: "card-body d-flex flex-column gap-3",
                    form { autocomplete: "off",
                        div { class: "row g-3",
                            div { class: "col-md-8",
                                TextField { label: i18n.tr("SMTP Server"), value: server, placeholder: "smtp.example.com".to_string() }
                            }
                            div { class: "col-md-4",
                                TextField { label: i18n.tr("Port"), value: port, kind: "number".to_string() }
                            }
                            div { class: "col-md-6",
                                SelectField {
                                    label: i18n.tr("Encryption"),
                                    value: encryption,
                                    options: vec![
                                        ("".to_string(), i18n.tr("None")),
                                        ("starttls".to_string(), "STARTTLS".to_string()),
                                        ("ssl".to_string(), "SSL/TLS".to_string()),
                                    ],
                                }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Username"), value: username }
                            }
                            div { class: "col-md-6",
                                PasswordField { label: i18n.tr("Password"), value: password }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Send From"), value: from, placeholder: "WireGate <vpn@example.com>".to_string() }
                            }
                        }
                    }
                    div { class: "input-group",
                        input {
                            class: "form-control rounded-start-3",
                            r#type: "email",
                            placeholder: i18n.tr("Recipient email address"),
                            value: "{receiver}",
                            oninput: move |event| receiver.set(event.value()),
                        }
                        button {
                            id: "button-addon2",
                            class: "btn bg-primary-subtle text-primary-emphasis border-primary-subtle rounded-end-3",
                            r#type: "button",
                            disabled: !ready(),
                            onclick: move |_| send_open.set(true),
                            i { class: "bi bi-envelope-fill me-2" }
                            {i18n.tr("Send Test Email")}
                        }
                    }
                    div {
                        label { class: "text-muted mb-1", r#for: "email_template",
                            strong { small { {i18n.tr("Email Template")} } }
                        }
                        textarea {
                            class: "form-control rounded-3 font-monospace",
                            id: "email_template",
                            rows: "8",
                            value: "{template}",
                            oninput: move |event| template.set(event.value()),
                        }
                    }
                    div { class: "d-flex align-items-center",
                        span {
                            class: if ready() { "badge bg-success-subtle text-success-emphasis" } else { "badge bg-secondary-subtle text-secondary-emphasis" },
                            if ready() { {i18n.tr("Ready")} } else { {i18n.tr("Not Configured")} }
                        }
                        button {
                            class: "btn bg-success-subtle text-success-emphasis border-1 border-success-subtle rounded-3 shadow-sm ms-auto",
                            r#type: "button",
                            disabled: busy(),
                            onclick: save,
                            if busy() {
                                span { class: "spinner-border spinner-border-sm me-2" }
                            } else {
                                i { class: "bi bi-save2-fill me-2" }
                            }
                            {i18n.tr("Save Email Settings")}
                        }
                    }
                }
            }
        }

        Modal { title: i18n.tr("Send test email"), open: send_open,
            div { class: "stack",
                TextField { label: i18n.tr("Recipient"), value: receiver, kind: "email".to_string() }
                TextField { label: i18n.tr("Subject"), value: subject }
                TextArea { label: i18n.tr("Body"), value: body, rows: 5, monospace: false }
                div { class: "modal-actions",
                    Button { variant: "secondary".to_string(), onclick: move |_| send_open.set(false), {i18n.tr("Cancel")} }
                    Button { variant: "primary".to_string(), loading: sending(), onclick: send, {i18n.tr("Send")} }
                }
            }
        }
    }
}

#[component]
fn DatabaseSection(api: Arc<ApiClient>) -> Element {
    let i18n = use_i18n();
    let toasts = use_toasts();
    let loading = use_signal(|| true);
    let mode = use_signal(String::new);
    let redis_host = use_signal(String::new);
    let redis_port = use_signal(String::new);
    let redis_db = use_signal(String::new);
    let redis_password = use_signal(String::new);
    let pg_host = use_signal(String::new);
    let pg_port = use_signal(String::new);
    let pg_db = use_signal(String::new);
    let pg_user = use_signal(String::new);
    let pg_password = use_signal(String::new);
    let pg_ssl = use_signal(String::new);
    let cache_enabled = use_signal(|| true);
    let cache_ttl = use_signal(|| "300".to_string());
    let stats = use_signal(|| Value::Null);
    let busy = use_signal(|| false);
    let test_busy = use_signal(|| false);
    let test_result = use_signal(|| Option::<(bool, String)>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut loading = loading;
            let mut mode = mode;
            let mut redis_host = redis_host;
            let mut redis_port = redis_port;
            let mut redis_db = redis_db;
            let mut redis_password = redis_password;
            let mut pg_host = pg_host;
            let mut pg_port = pg_port;
            let mut pg_db = pg_db;
            let mut pg_user = pg_user;
            let mut pg_password = pg_password;
            let mut pg_ssl = pg_ssl;
            let mut cache_enabled = cache_enabled;
            let mut cache_ttl = cache_ttl;
            let mut stats = stats;
            if let Ok(envelope) = api.get(api::DATABASE_CONFIG).await {
                if let Ok(config) = api::envelope(envelope) {
                    mode.set(api::string_at(&config, &["mode"]));
                    redis_host.set(api::string_at(&config, &["redis", "host"]));
                    redis_port.set(api::string_at(&config, &["redis", "port"]));
                    redis_db.set(api::string_at(&config, &["redis", "db"]));
                    redis_password.set(api::string_at(&config, &["redis", "password"]));
                    pg_host.set(api::string_at(&config, &["postgres", "host"]));
                    pg_port.set(api::string_at(&config, &["postgres", "port"]));
                    pg_db.set(api::string_at(&config, &["postgres", "db"]));
                    pg_user.set(api::string_at(&config, &["postgres", "user"]));
                    pg_password.set(api::string_at(&config, &["postgres", "password"]));
                    pg_ssl.set(api::string_at(&config, &["postgres", "ssl_mode"]));
                    cache_enabled.set(api::bool_at(&config, &["cache", "enabled"]));
                    cache_ttl.set(api::string_at(&config, &["cache", "ttl"]));
                }
            }
            if let Ok(envelope) = api.get(api::DATABASE_STATS).await {
                if let Ok(value) = api::envelope(envelope) {
                    stats.set(value);
                }
            }
            loading.set(false);
        }
    });

    let payload = move || {
        json!({
            "redis": {
                "host": (redis_host)(),
                "port": (redis_port)(),
                "db": (redis_db)(),
                "password": (redis_password)(),
            },
            "postgres": {
                "host": (pg_host)(),
                "port": (pg_port)(),
                "db": (pg_db)(),
                "user": (pg_user)(),
                "password": (pg_password)(),
                "ssl_mode": (pg_ssl)(),
            },
            "cache": {
                "enabled": (cache_enabled)(),
                "ttl": (cache_ttl)().parse::<i64>().unwrap_or(300),
            }
        })
    };

    let save = {
        let api = api.clone();
        let payload = payload.clone();
        move |_| {
            let api = api.clone();
            let body = payload();
            let mut busy = busy;
            let toasts = toasts;
            busy.set(true);
            spawn(async move {
                match api.post(api::DATABASE_CONFIG, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => toasts.success(i18n.tr("Database configuration saved")),
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(false);
            });
        }
    };

    let test = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let body = payload();
            let mut test_busy = test_busy;
            let mut test_result = test_result;
            test_busy.set(true);
            spawn(async move {
                match api.post(api::DATABASE_TEST, body).await {
                    Ok(envelope) => {
                        let message = envelope
                            .message
                            .clone()
                            .or(envelope.error.clone())
                            .unwrap_or_else(|| {
                                if envelope.status {
                                    i18n.tr("All connections succeeded")
                                } else {
                                    i18n.tr("One or more connections failed")
                                }
                            });
                        test_result.set(Some((envelope.status, message)));
                    }
                    Err(api_error) => test_result.set(Some((false, api_error.message()))),
                }
                test_busy.set(false);
            });
        }
    };

    let clear_cache = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let toasts = toasts;
            spawn(async move {
                match api.post(api::DATABASE_CLEAR_CACHE, json!({})).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => toasts.success(i18n.tr("Cache cleared")),
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        }
    };

    rsx! {
        if *loading.read() {
            Spinner {}
        } else {
            div { class: "d-flex gap-3 flex-column",
                div { class: "card rounded-3",
                    div { class: "card-header",
                        h6 { class: "my-2", {i18n.tr("Redis Configuration")} }
                    }
                    div { class: "card-body",
                        div { class: "row g-3",
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Redis Host"), value: redis_host }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Redis Port"), value: redis_port, kind: "number".to_string() }
                            }
                            div { class: "col-md-6",
                                PasswordField { label: i18n.tr("Redis Password"), value: redis_password, placeholder: i18n.tr("Leave blank to keep saved password") }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Redis Database"), value: redis_db, kind: "number".to_string() }
                            }
                        }
                    }
                }

                div { class: "card rounded-3",
                    div { class: "card-header",
                        h6 { class: "my-2", {i18n.tr("PostgreSQL Configuration")} }
                    }
                    div { class: "card-body",
                        div { class: "row g-3",
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("PostgreSQL Host"), value: pg_host }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("PostgreSQL Port"), value: pg_port, kind: "number".to_string() }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Database Name"), value: pg_db }
                            }
                            div { class: "col-md-6",
                                TextField { label: i18n.tr("Username"), value: pg_user }
                            }
                            div { class: "col-md-6",
                                PasswordField { label: i18n.tr("Password"), value: pg_password, placeholder: i18n.tr("Leave blank to keep saved password") }
                            }
                            div { class: "col-md-6",
                                SelectField {
                                    label: i18n.tr("SSL Mode"),
                                    value: pg_ssl,
                                    options: vec![
                                        ("disable".to_string(), i18n.tr("Disable")),
                                        ("allow".to_string(), i18n.tr("Allow")),
                                        ("prefer".to_string(), i18n.tr("Prefer")),
                                        ("require".to_string(), i18n.tr("Require")),
                                        ("verify-ca".to_string(), i18n.tr("Verify CA")),
                                        ("verify-full".to_string(), i18n.tr("Verify Full")),
                                    ],
                                }
                            }
                        }
                    }
                }

                div { class: "card rounded-3",
                    div { class: "card-header",
                        h6 { class: "my-2", {i18n.tr("Cache Configuration")} }
                    }
                    div { class: "card-body",
                        if let Some((ok, message)) = (test_result)() {
                            div {
                                class: if ok { "alert alert-success" } else { "alert alert-danger" },
                                "{message}"
                            }
                        }
                        div { class: "row g-3 align-items-end",
                            div { class: "col-md-6",
                                Toggle { label: i18n.tr("Enable Caching"), checked: cache_enabled }
                            }
                            div { class: "col-md-6",
                                TextField {
                                    label: i18n.tr("Cache TTL (seconds)"),
                                    value: cache_ttl,
                                    kind: "number".to_string(),
                                    disabled: !cache_enabled(),
                                }
                            }
                        }
                        div { class: "d-flex gap-2",
                            button {
                                class: "btn bg-danger-subtle text-danger-emphasis border-danger-subtle rounded-3",
                                r#type: "button",
                                onclick: clear_cache,
                                i { class: "bi bi-trash me-2" }
                                {i18n.tr("Clear Cache")}
                            }
                            button {
                                class: "btn btn-secondary rounded-3 ms-auto",
                                r#type: "button",
                                disabled: test_busy(),
                                onclick: test,
                                if test_busy() {
                                    span { class: "spinner-border spinner-border-sm me-2" }
                                } else {
                                    i { class: "bi bi-plug me-2" }
                                }
                                {i18n.tr("Test Connections")}
                            }
                            button {
                                class: "btn bg-success-subtle text-success-emphasis border-success-subtle rounded-3",
                                r#type: "button",
                                disabled: busy(),
                                onclick: save,
                                if busy() {
                                    span { class: "spinner-border spinner-border-sm me-2" }
                                } else {
                                    i { class: "bi bi-save2-fill me-2" }
                                }
                                {i18n.tr("Save")}
                            }
                        }
                    }
                }

                div { class: "card rounded-3",
                    div { class: "card-header d-flex align-items-center",
                        h6 { class: "my-2", {i18n.tr("Database Statistics")} }
                        small { class: "text-muted ms-auto",
                            {format!("{} {}", i18n.tr("Mode:"), if mode().is_empty() { "sqlite".to_string() } else { mode() })}
                        }
                    }
                    div { class: "card-body",
                        div { class: "row g-3",
                            div { class: "col-md-3",
                                small { class: "text-muted d-block", {i18n.tr("Configurations")} }
                                strong { {format!("{}", api::f64_at(&stats(), &["total_configurations"]) as i64)} }
                            }
                            div { class: "col-md-3",
                                small { class: "text-muted d-block", {i18n.tr("Peers")} }
                                strong { {format!("{}", api::f64_at(&stats(), &["total_peers"]) as i64)} }
                            }
                            div { class: "col-md-3",
                                small { class: "text-muted d-block", "PostgreSQL" }
                                strong {
                                    if api::bool_at(&stats(), &["postgres_connected"]) {
                                        {i18n.tr("Connected")}
                                    } else {
                                        {i18n.tr("Standalone")}
                                    }
                                }
                            }
                            div { class: "col-md-3",
                                small { class: "text-muted d-block", "Redis" }
                                strong {
                                    if api::bool_at(&stats(), &["redis_connected"]) {
                                        {i18n.tr("Connected")}
                                    } else {
                                        {i18n.tr("Disabled")}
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
