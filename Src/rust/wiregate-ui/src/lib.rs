// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Shared Dioxus UI for WireGate web and desktop.

pub mod api;
pub mod auth;
pub mod components;
pub mod i18n;
pub mod live;
pub mod pages;
pub mod platform;
pub mod router;
pub mod shell;
pub mod toast;
pub mod util;

use std::sync::Arc;

use dioxus::prelude::*;
use wiregate_client::ApiClient;

use auth::{use_auth, ApiContext, Auth};
use i18n::{use_i18n, I18n};
use live::Live;
use platform::Platform;
use toast::Toasts;

#[derive(Clone)]
pub struct Services {
    pub platform: Arc<dyn Platform>,
}

impl Services {
    pub fn new() -> Self {
        Self {
            platform: platform::default_platform(),
        }
    }
}

impl Default for Services {
    fn default() -> Self {
        Self::new()
    }
}

pub fn use_services() -> Services {
    use_context::<Services>()
}

fn default_client() -> ApiClient {
    #[cfg(target_arch = "wasm32")]
    {
        ApiClient::browser()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        ApiClient::native("https://127.0.0.1:6060")
    }
}

/// Root component shared by the browser and desktop entrypoints.
#[component]
pub fn App() -> Element {
    rsx! {
        AppRoot { client: default_client() }
    }
}

/// Root component for hosts that own the API client (desktop profiles,
/// embedded builds, tests). The client must already be configured with the
/// right base URL and TLS trust before it is handed to the UI.
#[component]
pub fn AppRoot(client: ApiClient) -> Element {
    let client = use_hook(|| Arc::new(client));
    use_context_provider(|| ApiContext::new(client.clone()));
    use_context_provider(I18n::new);
    use_context_provider(Toasts::new);
    use_context_provider(|| Auth::new(client));
    use_context_provider(Live::new);
    use_context_provider(Services::new);

    let auth = use_auth();
    let mut i18n = use_i18n();
    let services = use_services();
    let auth_bootstrap = auth.clone();

    use_future(move || {
        let mut auth = auth_bootstrap.clone();
        async move {
            auth.bootstrap().await;
        }
    });

    let auth_theme = auth.clone();
    let services_theme = services.clone();
    use_effect(move || {
        let theme = (auth_theme.theme)();
        services_theme.platform.set_theme(&theme);
        let language = (auth_theme.language)();
        i18n.set_language(&language, true);
    });

    let logo = asset!("/assets/img/logo.png");
    let tor = asset!("/assets/img/tor.svg");
    let favicon = asset!("/assets/favicon.png");
    let icon_font = asset!("/assets/vendor/fonts/bootstrap-icons.woff2");
    let icon_font_css = format!(
        "@font-face{{font-display:block;font-family:bootstrap-icons;src:url('{icon_font}') format('woff2');}}"
    );

    // The original dashboard stylesheet references these images by absolute
    // URL. Expose their bundled asset URLs as inherited CSS variables instead
    // so the stylesheet keeps working under the strict self-only CSP.
    let asset_vars = format!("--wg-logo-url: url('{logo}'); --wg-tor-url: url('{tor}');");

    rsx! {
        document::Meta { name: "mobile-web-app-capable", content: "yes" }
        document::Meta { name: "apple-mobile-web-app-capable", content: "yes" }
        document::Meta { name: "application-name", content: "WireGate" }
        document::Meta { name: "apple-mobile-web-app-title", content: "WireGate" }
        document::Meta {
            name: "robots",
            content: "noindex, nofollow, noarchive, nosnippet, noimageindex",
        }
        document::Meta { name: "theme-color", content: "#343a40" }
        document::Stylesheet { href: asset!("/assets/vendor/bootstrap.min.css") }
        document::Style { "{icon_font_css}" }
        document::Stylesheet { href: asset!("/assets/vendor/bootstrap-icons.css") }
        document::Stylesheet { href: asset!("/assets/vendor/animate.compat.css") }
        document::Stylesheet { href: asset!("/assets/legacy/dashboard.css") }
        document::Stylesheet { href: asset!("/assets/main.css") }
        document::Link { rel: "icon", href: favicon }
        div { id: "app", style: "{asset_vars}",
            Router::<router::Route> {}
            components::ToastCenter {}
        }
    }
}

pub use router::Route;

/// Milliseconds since the Unix epoch, available on both web and native.
pub fn now_millis() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as f64)
            .unwrap_or(0.0)
    }
}
