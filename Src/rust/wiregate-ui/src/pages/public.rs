// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use crate::api;
use crate::auth::use_api;
use crate::components::QrCodeImage;
use crate::i18n::use_i18n;
use crate::use_services;

#[derive(Clone, PartialEq)]
enum ShareState {
    Loading,
    Missing,
    Loaded { file_name: String, file: String },
    Failed(String),
}

fn query_param(name: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let search = web_sys::window()?.location().search().ok()?;
        let query = search.strip_prefix('?').unwrap_or(&search);
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if key.eq_ignore_ascii_case(name) {
                return Some(percent_decode(value));
            }
        }
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = name;
        None
    }
}

#[cfg(target_arch = "wasm32")]
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    output.push(byte);
                    index += 3;
                    continue;
                }
                output.push(bytes[index]);
            }
            b'+' => output.push(b' '),
            byte => output.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

#[component]
pub fn SharePage() -> Element {
    let api = use_api();
    let services = use_services();
    let i18n = use_i18n();
    let state = use_signal(|| ShareState::Loading);
    let mut theme = use_signal(|| "dark".to_string());

    let services_theme = services.clone();
    use_future(move || {
        let api = api.clone();
        let services = services_theme.clone();
        async move {
            let mut state = state;
            // Public theme endpoint works without authentication so shared links
            // still match the operator's chosen appearance.
            if let Ok(envelope) = api.get(api::DASHBOARD_THEME).await {
                if let Some(value) = envelope.data.as_ref().and_then(|value| value.as_str()) {
                    if !value.is_empty() {
                        theme.set(value.to_string());
                        services.platform.set_theme(value);
                    }
                }
            }
            let Some(share_id) = query_param("ShareID") else {
                state.set(ShareState::Missing);
                return;
            };
            if share_id.trim().is_empty() {
                state.set(ShareState::Missing);
                return;
            }
            match api
                .get_query(api::SHARE_GET, &[("ShareID", &share_id)])
                .await
            {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => {
                        let file_name = api::string_at(&data, &["fileName"]);
                        let file = api::string_at(&data, &["file"]);
                        if file.is_empty() {
                            state.set(ShareState::Missing);
                        } else {
                            state.set(ShareState::Loaded { file_name, file });
                        }
                    }
                    Err(message) => state.set(ShareState::Failed(message)),
                },
                Err(error) => state.set(ShareState::Failed(error.message())),
            }
        }
    });

    let current = state.read().clone();
    let services_download = services.clone();

    rsx! {
        div {
            class: "container-fluid login-container-fluid d-flex main pt-5 overflow-scroll",
            "data-bs-theme": "{theme}",
            div { class: "m-auto text-body", style: "width: 500px;",
                match current {
                    ShareState::Loading => rsx! {
                        div { class: "text-center py-5",
                            div { class: "spinner-border", role: "status" }
                            div { class: "mt-3 text-muted", "Loading shared peer…" }
                        }
                    },
                    ShareState::Missing | ShareState::Failed(_) => rsx! {
                        div { class: "text-center position-relative",
                            div { class: "animate__animated animate__fadeInUp",
                                h1 {
                                    style: "font-size: 20rem; filter: blur(1rem); animation-duration: 7s;",
                                    class: "animate__animated animate__flash animate__infinite",
                                    i { class: "bi bi-file-binary" }
                                }
                            }
                            div {
                                class: "position-absolute w-100 h-100 top-0 start-0 d-flex animate__animated animate__fadeInUp",
                                style: "animation-delay: 0.1s;",
                                h3 { class: "m-auto",
                                    {i18n.tr("Oh no... This link is either expired or invalid.")}
                                }
                            }
                        }
                    },
                    ShareState::Loaded { ref file_name, ref file } => {
                        let name = file_name.clone();
                        let contents = file.clone();
                        rsx! {
                            div { class: "d-flex align-items-center flex-column gap-3",
                                div { class: "h1 dashboardLogo text-center animate__animated animate__fadeInUp",
                                    h6 { "WireGate" }
                                    {i18n.tr("Scan QR Code with the WireGuard App to add peer")}
                                }
                                div { class: "rounded-3 shadow animate__animated animate__fadeInUp mb-3",
                                    QrCodeImage { text: contents.clone(), size: 260 }
                                }
                                p {
                                    class: "text-muted animate__animated animate__fadeInUp mb-1",
                                    style: "animation-delay: 0.2s;",
                                    {i18n.tr("or click the button below to download the ")}
                                    samp { ".conf" }
                                    {i18n.tr(" file")}
                                }
                                button {
                                    class: "btn btn-lg bg-primary-subtle text-primary-emphasis border border-1 border-primary-subtle animate__animated animate__fadeInUp shadow-sm",
                                    style: "animation-delay: 0.25s;",
                                    title: "Download {name}.conf",
                                    onclick: {
                                        let services = services_download.clone();
                                        let name = name.clone();
                                        let contents = contents.clone();
                                        move |_| services.platform.download_bytes(
                                            &format!("{name}.conf"),
                                            contents.as_bytes(),
                                            "text/plain",
                                        )
                                    },
                                    i { class: "bi bi-download" }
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
pub fn PrivacyPage() -> Element {
    rsx! {
        div { class: "container py-4 privacy-page",
            div { class: "row justify-content-center",
                div { class: "col-lg-10 col-xl-8",
                    div { class: "card shadow-sm",
                        div { class: "card-header",
                            h1 { class: "h3 mb-0", "Privacy Policy" }
                            p { class: "text-muted mb-0", "Last Updated: November 2, 2025" }
                        }
                        div { class: "card-body",
                            section { class: "mb-4",
                                h2 { "1. Introduction" }
                                p {
                                    "WireGate is a self-hosted VPN dashboard that you run on your own server. This Privacy Policy explains how WireGate handles your data when you use the dashboard."
                                }
                                p {
                                    strong { "Important:" }
                                    " WireGate is designed to be completely self-hosted. All your data remains on your server and is never transmitted to external servers. The only external communication is a one-way fetch from GitHub to check for available updates (no data is sent)."
                                }
                            }
                            section { class: "mb-4",
                                h2 { "2. Data Collection" }
                                p {
                                    strong { "WireGate does not collect or transmit user data to external servers." }
                                    " All information remains on your server:"
                                }
                                ul {
                                    li { strong { "Configuration Data:" } " WireGuard configurations, peer information, and network settings are stored locally on your server" }
                                    li { strong { "Account Information:" } " Username and password for dashboard access are stored only on your server" }
                                    li { strong { "Usage Data:" } " Network traffic statistics and connection logs remain on your server" }
                                    li { strong { "Session Information:" } " Authentication tokens and session data are stored locally" }
                                }
                                p {
                                    "WireGate does not use analytics, tracking pixels, or any data collection mechanisms that send information to third parties."
                                }
                            }
                            section { class: "mb-4",
                                h2 { "3. External Communications" }
                                h3 { "3.1 Update Status Checks" }
                                p {
                                    "WireGate automatically checks for software updates by fetching version information from GitHub. This check:"
                                }
                                ul {
                                    li { strong { "Fetches version information from GitHub" } " - WireGate downloads a public list of available versions" }
                                    li { strong { "Compares locally" } " - The comparison between your current version and available versions happens on your server" }
                                    li { strong { "No data transmitted" } " - Your version number, configuration data, or any other information is never sent to external servers" }
                                }
                                p {
                                    "This is a one-way fetch operation - WireGate downloads public information but never uploads any data about your installation."
                                }
                                h3 { "3.2 Third-Party Service Integrations" }
                                p {
                                    "WireGate may optionally integrate with external services (such as OpenStreetMap for network mapping) only if you explicitly configure such integrations. These services have their own privacy policies, and any data sent to them is done so at your discretion."
                                }
                            }
                            section { class: "mb-4",
                                h2 { "4. Data Storage and Security" }
                                p {
                                    "All your data is stored locally on your server. You have complete control over:"
                                }
                                ul {
                                    li { "Where data is stored (database location and configuration)" }
                                    li { "How data is backed up" }
                                    li { "Data retention policies" }
                                    li { "Access controls and authentication settings" }
                                }
                                h3 { "Security Features" }
                                p { "WireGate includes security features to protect your self-hosted installation:" }
                                ul {
                                    li { "Encrypted authentication tokens and secure session management" }
                                    li { "Rate limiting and brute force protection" }
                                    li { "CSRF protection for state-changing operations" }
                                    li { "Security headers and policies" }
                                    li { "Optional two-factor authentication (TOTP)" }
                                }
                            }
                            section { class: "mb-4",
                                h2 { "5. Your Control" }
                                p {
                                    "Since WireGate is self-hosted, you have complete control over your data:"
                                }
                                ul {
                                    li { strong { "Full Access:" } " You can view, modify, or delete any data stored by WireGate" }
                                    li { strong { "Export:" } " You can export your configuration data at any time" }
                                    li { strong { "Backup:" } " You control backup and retention policies" }
                                    li { strong { "Deletion:" } " You can delete all data by removing the installation or database" }
                                    li { strong { "Privacy:" } " No data leaves your server unless you explicitly configure it" }
                                }
                            }
                            section { class: "mb-4",
                                h2 { "6. Cookies and Local Storage" }
                                p {
                                    "WireGate uses essential session cookies and authentication tokens to maintain your login session. These are stored locally in your browser and on your server. WireGate does not use:"
                                }
                                ul {
                                    li { "Third-party analytics cookies" }
                                    li { "Advertising or tracking pixels" }
                                    li { "Cross-site tracking mechanisms" }
                                    li { "Persistent cookies beyond session management" }
                                }
                            }
                            section { class: "mb-4",
                                h2 { "7. No Data Sharing" }
                                p {
                                    "WireGate does not share, sell, trade, or transmit your data to any external parties. Since the application runs on your server, all data remains under your control."
                                }
                            }
                            section { class: "mb-4",
                                h2 { "8. Open Source and Transparency" }
                                p {
                                    "WireGate is open source software. You can review the source code to verify:"
                                }
                                ul {
                                    li { "What data is stored locally" }
                                    li { "What external communications (if any) are made" }
                                    li { "How security features are implemented" }
                                    li { "That no hidden data collection occurs" }
                                }
                            }
                            section { class: "mb-4",
                                h2 { "9. Contact and Support" }
                                p {
                                    "If you have questions about WireGate's privacy practices or how it handles data, please refer to the project documentation or GitHub repository. Since WireGate is self-hosted, your system administrator is responsible for your specific installation."
                                }
                            }
                            section { class: "mb-4",
                                h2 { "10. Changes to This Privacy Policy" }
                                p {
                                    "This Privacy Policy may be updated from time to time to reflect changes in WireGate functionality. The \"Last Updated\" date at the top indicates when changes were made. Since WireGate is self-hosted, you control when and if you update to newer versions."
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
