// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::sync::Arc;

use dioxus::prelude::*;
use serde_json::Value;
use wiregate_client::ApiClient;

use crate::api;
use crate::auth::{use_auth, SessionState};
use crate::components::{MatrixRain, Modal, ProtocolBadge};
use crate::i18n::use_i18n;
use crate::live::{use_live, use_live_connection};
use crate::platform::sleep_ms;
use crate::router::{route_title, PageTitle, Route};

#[component]
pub fn Shell() -> Element {
    let auth = use_auth();
    let live = use_live();
    let i18n = use_i18n();
    let mut sidebar_open = use_signal(|| false);
    let mut configurations = use_signal(Vec::<Value>::new);
    let mut configurations_collapsed = use_signal(|| false);
    let mut tools_collapsed = use_signal(|| false);
    let mut show_protocol_badges = use_signal(|| false);
    let mut changelog_open = use_signal(|| false);
    let changelog_entries = use_signal(Vec::<String>::new);
    let changelog_loading = use_signal(|| false);
    let mut loading_bar = use_signal(|| "loading");
    let navigator = navigator();
    let route = use_route::<Route>();

    let logo = asset!("/assets/img/logo.png");

    use_live_connection();

    use_effect(move || match (auth.state)() {
        SessionState::Anonymous => {
            navigator.push(Route::SignIn {});
        }
        SessionState::Setup => {
            navigator.push(Route::Welcome {});
        }
        _ => {}
    });

    // Initial loading bar animation (the original store drives this globally;
    // the port keeps the same four-pixel header bar for route transitions).
    use_future(move || async move {
        sleep_ms(500).await;
        loading_bar.set("loadingDone");
        sleep_ms(1_200).await;
        loading_bar.set("");
    });

    // Load the sidebar configuration list immediately, then keep it in sync
    // with the dashboard WebSocket.
    let config_api = auth.api.clone();
    use_future(move || {
        let api = config_api.clone();
        async move {
            if let Ok(envelope) = api.get(api::CONFIGURATIONS).await {
                if let Some(Value::Array(items)) = envelope.data {
                    configurations.set(items);
                }
            }
        }
    });
    use_effect(move || {
        let live_items = (live.configurations)();
        if !live_items.is_empty() {
            configurations.set(live_items);
        }
    });

    if !auth.is_authenticated() {
        return rsx! {
            div { class: "app-loading",
                div { class: "spinner-border text-light", role: "status" }
                p { class: "mb-0", "Loading WireGate…" }
            }
        };
    }

    let version = auth
        .dashboard
        .read()
        .as_ref()
        .map(|data| api::string_at(data, &["Server", "version"]))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "3.0.0".to_string());
    let theme = (auth.theme)();
    let page_title = route_title(&route);

    let on_sign_out = {
        let auth_state = auth.clone();
        let navigator = navigator;
        move |_| {
            let mut auth_state = auth_state.clone();
            spawn(async move {
                auth_state.sign_out().await;
                navigator.push(Route::SignIn {});
            });
        }
    };

    let changelog_api = auth.api.clone();

    let mut close_sidebar = move || sidebar_open.set(false);
    let mut toggle_configs = move || configurations_collapsed.set(!configurations_collapsed());
    let mut toggle_tools = move || tools_collapsed.set(!tools_collapsed());
    let mut toggle_badges = move || show_protocol_badges.set(!show_protocol_badges());

    let home_active = matches!(route, Route::ConfigList {});
    let settings_active = matches!(route, Route::Settings {});
    let system_active = matches!(route, Route::SystemStatus {});
    let tor_active = matches!(route, Route::TorConfiguration {});
    let tcp_active =
        matches!(route, Route::TcpTunnel {}) || matches!(route, Route::TlsPipeLegacy {});
    let ping_active = matches!(route, Route::Ping {});
    let traceroute_active = matches!(route, Route::Traceroute {});
    let restore_active = matches!(route, Route::RestoreConfiguration {});
    let mesh_active = matches!(route, Route::MeshNetwork {});
    let new_config_active = matches!(route, Route::NewConfiguration {});

    rsx! {
        PageTitle { title: page_title }
        div {
            class: "loading-bar-top position-absolute loadingBar top-0 start-0 {loading_bar()}",
        }
        nav { class: "navbar bg-dark sticky-top", "data-bs-theme": "dark",
            div { class: "container-fluid d-flex text-body align-items-center",
                Link { to: Route::ConfigList {}, class: "navbar-brand mb-0 h1 d-flex align-items-center",
                    img { src: logo, alt: "WireGate Logo", class: "navbar-logo me-2" }
                    div { class: "d-flex flex-column",
                        span { class: "navbar-title", "WireGate" }
                        small { class: "navbar-subtitle", "Dashboard" }
                    }
                }
                a {
                    role: "button",
                    class: "navbarBtn text-body navbar-toggle-btn",
                    onclick: move |_| sidebar_open.set(!sidebar_open()),
                    if *sidebar_open.read() {
                        i { class: "bi bi-x-lg" }
                    } else {
                        i { class: "bi bi-list" }
                    }
                }
            }
        }

        div {
            class: "container-fluid flex-grow-1 main",
            "data-bs-theme": "{theme}",
            div { class: "row h-100",
                div {
                    class: if *sidebar_open.read() {
                        "col-12 col-lg-2 d-md-block p-2 navbar-container active"
                    } else {
                        "col-12 col-lg-2 d-md-block p-2 navbar-container"
                    },
                    "data-bs-theme": "{theme}",
                    nav {
                        id: "sidebarMenu",
                        class: "bg-body-tertiary sidebar border h-100 rounded-3 shadow overflow-y-scroll",
                        div { class: "sidebar-sticky",
                            // Brand + matrix rain (NavBrand.vue)
                            div {
                                class: "text-white m-0 py-3 mb-3 nav-brand d-flex flex-wrap align-items-center justify-content-between d-none d-md-flex matrix-rain-bg",
                                MatrixRain { id: "sidebar-matrix".to_string(), opacity: 0.3 }
                                div { class: "position-relative d-flex align-items-center",
                                    div { class: "responsive-title-container d-flex",
                                        div { class: "logo-column me-2",
                                            img { src: logo, alt: "WireGate Logo", class: "logo-image" }
                                        }
                                        div { class: "title-column",
                                            div { class: "responsive-title", "WireGate" }
                                            div { class: "responsive-subtitle", "Dashboard" }
                                        }
                                    }
                                }
                            }

                            // Primary links
                            ul { class: "nav flex-column px-2 mt-2",
                                li { class: "nav-item",
                                    Link {
                                        to: Route::ConfigList {},
                                        class: if home_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                        onclick: move |_| close_sidebar(),
                                        i { class: "bi bi-house me-2" }
                                        {i18n.tr("Home")}
                                    }
                                }
                                li { class: "nav-item",
                                    Link {
                                        to: Route::Settings {},
                                        class: if settings_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                        onclick: move |_| close_sidebar(),
                                        i { class: "bi bi-gear me-2" }
                                        {i18n.tr("Settings")}
                                    }
                                }
                            }

                            hr { class: "text-body" }

                            // Configurations
                            div { class: "sidebar-section",
                                div {
                                    class: "sidebar-heading px-3 mt-4 mb-3 text-muted d-flex align-items-center justify-content-between",
                                    role: "button",
                                    onclick: move |_| toggle_configs(),
                                    div { class: "d-flex align-items-center",
                                        i { class: "bi bi-body-text me-2" }
                                        {i18n.tr("Configurations")}
                                    }
                                    div { class: "d-flex align-items-center",
                                        button {
                                            class: "btn btn-sm btn-outline-secondary protocol-toggle me-2",
                                            r#type: "button",
                                            title: if *show_protocol_badges.read() {
                                                "Hide Protocol Badges"
                                            } else {
                                                "Show Protocol Badges"
                                            },
                                            onclick: move |event| {
                                                event.stop_propagation();
                                                toggle_badges();
                                            },
                                            i {
                                                class: if *show_protocol_badges.read() {
                                                    "bi bi-eye"
                                                } else {
                                                    "bi bi-eye-slash"
                                                }
                                            }
                                        }
                                        i {
                                            class: if *configurations_collapsed.read() {
                                                "bi bi-chevron-right"
                                            } else {
                                                "bi bi-chevron-down"
                                            }
                                        }
                                    }
                                }
                                div {
                                    class: if *configurations_collapsed.read() { "collapse" } else { "collapse show" },
                                    ul { class: "nav flex-column px-2",
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::NewConfiguration {},
                                                class: if new_config_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-plus-circle me-2" }
                                                {i18n.tr("New Configuration")}
                                            }
                                        }
                                        for config in configurations.read().iter() {
                                            {
                                                let name = api::string_at(config, &["Name"]);
                                                let active = match &route {
                                                    Route::Peers { id } => id == &name,
                                                    Route::ConfigurationHome { id } => id == &name,
                                                    _ => false,
                                                };
                                                let running = api::bool_at(config, &["Status"]);
                                                let protocol = api::string_at(config, &["Protocol"]);
                                                let has_tor = api::bool_at(config, &["HasTor"]);
                                                rsx! {
                                                    li { class: "nav-item",
                                                        Link {
                                                            to: Route::Peers { id: name.clone() },
                                                            class: if active {
                                                                "nav-link nav-conf-link rounded-3 active"
                                                            } else {
                                                                "nav-link nav-conf-link rounded-3"
                                                            },
                                                            onclick: move |_| close_sidebar(),
                                                            span {
                                                                class: if running { "dot me-2 active" } else { "dot me-2" },
                                                            }
                                                            div { class: "d-flex align-items-center",
                                                                span { class: "configuration-name", "{name}" }
                                                                if *show_protocol_badges.read() {
                                                                    span { class: "protocol-badge-small ms-2",
                                                                        ProtocolBadge {
                                                                            protocol: protocol.clone(),
                                                                            has_tor,
                                                                            mini: true,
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

                            hr { class: "text-body" }

                            // Tools
                            div { class: "sidebar-section",
                                div {
                                    class: "sidebar-heading px-3 mt-4 mb-3 text-muted d-flex align-items-center justify-content-between",
                                    role: "button",
                                    onclick: move |_| toggle_tools(),
                                    div { class: "d-flex align-items-center",
                                        i { class: "bi bi-tools me-2" }
                                        {i18n.tr("Tools")}
                                    }
                                    i {
                                        class: if *tools_collapsed.read() {
                                            "bi bi-chevron-right"
                                        } else {
                                            "bi bi-chevron-down"
                                        }
                                    }
                                }
                                div {
                                    class: if *tools_collapsed.read() { "collapse" } else { "collapse show" },
                                    ul { class: "nav flex-column px-2",
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::SystemStatus {},
                                                class: if system_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-pc-display me-2" }
                                                {i18n.tr("System Status")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::TorConfiguration {},
                                                class: if tor_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi tor-logo me-2" }
                                                {i18n.tr("Tor Configuration")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::TcpTunnel {},
                                                class: if tcp_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-ethernet me-2 tcp-tunnel-icon" }
                                                {i18n.tr("TCP Tunnel")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::Ping {},
                                                class: if ping_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-broadcast me-2 icon-broadcast" }
                                                {i18n.tr("Ping")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::Traceroute {},
                                                class: if traceroute_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-diagram-2 me-2 icon-diagram" }
                                                {i18n.tr("Traceroute")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::RestoreConfiguration {},
                                                class: if restore_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-cloud-upload me-2 icon-cloud-upload" }
                                                {i18n.tr("Upload & Restore")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            Link {
                                                to: Route::MeshNetwork {},
                                                class: if mesh_active { "nav-link rounded-3 active" } else { "nav-link rounded-3" },
                                                onclick: move |_| close_sidebar(),
                                                i { class: "bi bi-diagram-3 me-2" }
                                                {i18n.tr("Mesh Networks")}
                                            }
                                        }
                                        li { class: "nav-item mb-2",
                                            a {
                                                class: "nav-link rounded-3",
                                                role: "button",
                                                onclick: {
                                                    let api = changelog_api.clone();
                                                    move |_| open_changelog_modal(
                                                        api.clone(),
                                                        changelog_open,
                                                        changelog_entries,
                                                        changelog_loading,
                                                    )
                                                },
                                                i { class: "bi bi-journal-text me-2" }
                                                {i18n.tr("Changelog")}
                                            }
                                        }
                                    }
                                }
                            }

                            hr { class: "text-body" }

                            // Sign out and version
                            ul { class: "nav flex-column px-2 mb-3",
                                li { class: "nav-item",
                                    a {
                                        class: "nav-link text-danger rounded-3 sign-out-link",
                                        role: "button",
                                        onclick: on_sign_out,
                                        i { class: "bi bi-box-arrow-left me-2" }
                                        {i18n.tr("Sign Out")}
                                    }
                                }
                                li { class: "nav-item mt-4",
                                    div { class: "d-flex align-items-center justify-content-center",
                                        div { class: "d-flex flex-column",
                                            small {
                                                class: "version-link text-center",
                                                title: "View Changelog",
                                                onclick: {
                                                    let api = changelog_api.clone();
                                                    move |_| open_changelog_modal(
                                                        api.clone(),
                                                        changelog_open,
                                                        changelog_entries,
                                                        changelog_loading,
                                                    )
                                                },
                                                strong { "{version}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if *changelog_open.read() {
                        Modal {
                            title: i18n.tr("Changelog"),
                            open: changelog_open,
                            wide: false,
                            div { class: "d-flex flex-column gap-3",
                                div { class: "p-3 border rounded-3 d-flex align-items-center justify-content-between",
                                    div {
                                        small { class: "text-muted", "Current Version" }
                                        div { class: "fw-bold", "{version}" }
                                    }
                                    i { class: "bi bi-journal-text fs-4" }
                                }
                                if *changelog_loading.read() {
                                    div { class: "text-center py-4",
                                        div { class: "spinner-border", role: "status" }
                                        div { class: "mt-2 text-muted", "Loading changelog…" }
                                    }
                                } else if changelog_entries.read().is_empty() {
                                    div { class: "text-center py-4 text-muted",
                                        i { class: "bi bi-exclamation-circle me-2" }
                                        "NO CHANGE LOG AVAILABLE"
                                    }
                                } else {
                                    ul { class: "changelog-list ps-4 mb-0",
                                        for entry in changelog_entries.read().iter() {
                                            li { class: "mb-2", "{entry}" }
                                        }
                                    }
                                }
                                div { class: "d-flex justify-content-end pt-2",
                                    button {
                                        class: "btn btn-dark btn-brand rounded-3",
                                        r#type: "button",
                                        onclick: move |_| changelog_open.set(false),
                                        "Close"
                                    }
                                }
                            }
                        }
                    }
                }

                main { class: "col-md-9 col-lg-10 overflow-y-scroll mb-0 pt-2",
                    Outlet::<Route> {}
                }
            }
        }
    }
}

fn open_changelog_modal(
    api: Arc<ApiClient>,
    mut open: Signal<bool>,
    mut entries: Signal<Vec<String>>,
    mut loading: Signal<bool>,
) {
    open.set(true);
    loading.set(true);
    spawn(async move {
        let result = api.get(api::CHANGELOG).await;
        let mut parsed = Vec::new();
        if let Ok(envelope) = result {
            if let Some(data) = envelope.data {
                if let Some(items) = data
                    .get("changelog")
                    .and_then(Value::as_array)
                    .or_else(|| data.as_array())
                {
                    for item in items {
                        if let Some(text) = item.as_str() {
                            parsed.push(text.to_string());
                        } else if let Some(text) = item.get("message").and_then(Value::as_str) {
                            parsed.push(text.to_string());
                        }
                    }
                } else if let Some(text) = data.as_str() {
                    parsed.extend(
                        text.lines()
                            .filter(|line| !line.trim().is_empty())
                            .map(str::to_string),
                    );
                }
            }
        }
        entries.set(parsed);
        loading.set(false);
    });
}
