// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use crate::pages;
use crate::pages::errors::ErrorPage;
use crate::pages::peers::PeersPage;
use crate::shell::Shell;

#[derive(Routable, Clone, PartialEq, Debug)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/")]
        ConfigList {},
        #[route("/settings")]
        Settings {},
        #[route("/tor-configuration")]
        TorConfiguration {},
        #[route("/tcp-tunnel")]
        TcpTunnel {},
        #[route("/tls-pipe")]
        TlsPipeLegacy {},
        #[route("/ping")]
        Ping {},
        #[route("/traceroute")]
        Traceroute {},
        #[route("/new_configuration")]
        NewConfiguration {},
        #[route("/restore_configuration")]
        RestoreConfiguration {},
        #[route("/system_status")]
        SystemStatus {},
        #[route("/mesh_network")]
        MeshNetwork {},
        #[route("/configuration/:id")]
        ConfigurationHome { id: String },
        #[route("/configuration/:id/peers")]
        Peers { id: String },
    #[end_layout]

    #[route("/signin")]
    SignIn {},
    #[route("/welcome")]
    Welcome {},
    #[route("/2FASetup")]
    TotpSetup {},
    #[route("/share")]
    Share {},
    #[route("/privacy")]
    Privacy {},
    #[route("/401")]
    Unauthorized {},
    #[route("/403")]
    Forbidden {},
    #[route("/429")]
    TooManyRequests {},
    #[route("/404")]
    NotFoundPage {},
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

/// Document titles mirroring the original Vue router metadata. Authenticated
/// routes are titled by `Shell`; public routes wrap themselves with `PageTitle`.
pub fn route_title(route: &Route) -> String {
    match route {
        Route::ConfigList {} => "WireGuard Configurations | WireGate".to_string(),
        Route::Settings {} => "Settings | WireGate".to_string(),
        Route::TorConfiguration {} => "Tor Configuration | WireGate".to_string(),
        Route::TcpTunnel {} | Route::TlsPipeLegacy {} => "TCP Tunnel Server | WireGate".to_string(),
        Route::Ping {} => "Ping | WireGate".to_string(),
        Route::Traceroute {} => "Traceroute | WireGate".to_string(),
        Route::NewConfiguration {} => "New Configuration | WireGate".to_string(),
        Route::RestoreConfiguration {} => "Restore Configuration | WireGate".to_string(),
        Route::SystemStatus {} => "System Status | WireGate".to_string(),
        Route::MeshNetwork {} => "Mesh Network Builder | WireGate".to_string(),
        Route::ConfigurationHome { id } | Route::Peers { id } => format!("{id} | WireGate"),
        Route::SignIn {} => "Sign In | WireGate".to_string(),
        Route::Welcome {} => "Welcome to WGDashboard | WireGate".to_string(),
        Route::TotpSetup {} => "Multi-Factor Authentication Setup | WireGate".to_string(),
        Route::Share {} => "Share | WireGate".to_string(),
        Route::Privacy {} => "Privacy Policy | WireGate".to_string(),
        Route::Unauthorized {} => "Unauthorized | WireGate".to_string(),
        Route::Forbidden {} => "Access Forbidden | WireGate".to_string(),
        Route::TooManyRequests {} => "Too Many Requests | WireGate".to_string(),
        Route::NotFoundPage {} | Route::NotFound { .. } => "Page Not Found | WireGate".to_string(),
    }
}

#[component]
pub(crate) fn PageTitle(title: String) -> Element {
    // `document::Title` uses `new Function(...)` inside dioxus-web, which the
    // dashboard's nonce-based CSP intentionally rejects (it would require
    // `unsafe-eval`). Set the title directly through the DOM on web instead;
    // the native desktop build can keep Dioxus' document abstraction.
    #[cfg(target_arch = "wasm32")]
    {
        use_effect(use_reactive!(|title| {
            if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                let _ = document.set_title(&title);
            }
        }));
        rsx! {}
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        rsx! {
            document::Title { "{title}" }
        }
    }
}

#[component]
pub fn ConfigList() -> Element {
    pages::config_list::ConfigListPage()
}

#[component]
pub fn Settings() -> Element {
    pages::settings::SettingsPage()
}

#[component]
pub fn TorConfiguration() -> Element {
    pages::tor::TorPage()
}

#[component]
pub fn TcpTunnel() -> Element {
    pages::tunnel::TunnelPage()
}

#[component]
pub fn TlsPipeLegacy() -> Element {
    let navigator = navigator();
    use_effect(move || {
        navigator.replace(Route::TcpTunnel {});
    });
    rsx! { {pages::loading_screen()} }
}

#[component]
pub fn Ping() -> Element {
    pages::tools::PingPage()
}

#[component]
pub fn Traceroute() -> Element {
    pages::tools::TraceroutePage()
}

#[component]
pub fn NewConfiguration() -> Element {
    pages::config_list::NewConfigurationPage()
}

#[component]
pub fn RestoreConfiguration() -> Element {
    pages::backups::RestorePage()
}

#[component]
pub fn SystemStatus() -> Element {
    pages::system_status::SystemStatusPage()
}

#[component]
pub fn MeshNetwork() -> Element {
    pages::mesh::MeshPage()
}

#[component]
pub fn ConfigurationHome(id: String) -> Element {
    let navigator = navigator();
    let target = id.clone();
    use_effect(move || {
        navigator.replace(Route::Peers { id: target.clone() });
    });
    rsx! { {pages::loading_screen()} }
}

#[component]
pub fn Peers(id: String) -> Element {
    rsx! { PeersPage { configuration: id } }
}

#[component]
pub fn SignIn() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::SignIn {}) }
        {pages::signin::SignInPage()}
    }
}

#[component]
pub fn Welcome() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::Welcome {}) }
        {pages::welcome::WelcomePage()}
    }
}

#[component]
pub fn TotpSetup() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::TotpSetup {}) }
        {pages::welcome::TotpSetupPage()}
    }
}

#[component]
pub fn Share() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::Share {}) }
        {pages::public::SharePage()}
    }
}

#[component]
pub fn Privacy() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::Privacy {}) }
        {pages::public::PrivacyPage()}
    }
}

#[component]
pub fn Unauthorized() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::Unauthorized {}) }
        ErrorPage { code: 401 }
    }
}

#[component]
pub fn Forbidden() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::Forbidden {}) }
        ErrorPage { code: 403 }
    }
}

#[component]
pub fn TooManyRequests() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::TooManyRequests {}) }
        ErrorPage { code: 429 }
    }
}

#[component]
pub fn NotFoundPage() -> Element {
    rsx! {
        PageTitle { title: route_title(&Route::NotFoundPage {}) }
        ErrorPage { code: 404 }
    }
}

#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    let _ = segments;
    rsx! {
        PageTitle { title: route_title(&Route::NotFoundPage {}) }
        ErrorPage { code: 404 }
    }
}
