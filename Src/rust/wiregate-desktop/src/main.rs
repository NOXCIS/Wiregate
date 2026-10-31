// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! WireGate desktop shell.
//!
//! The desktop binary owns connection profiles and TLS trust, then embeds the
//! same Dioxus UI that the browser build uses. No Python, no local web server:
//! the webview talks to the WireGate server's HTTP and WebSocket APIs directly.

mod profiles;

use std::path::PathBuf;

use dioxus::prelude::*;
use dioxus_desktop::{Config, LogicalSize, WindowBuilder};
use wiregate_client::ApiClient;

use profiles::{Profile, ProfileBook};

#[derive(Clone, PartialEq)]
struct Active {
    profile: Profile,
    client: ApiClient,
}

#[derive(Clone, Debug, PartialEq)]
struct Draft {
    id: String,
    name: String,
    base_url: String,
    insecure: bool,
    ca_cert_path: String,
    pinned_sha256: String,
    pin_confirmed: bool,
    api_key: String,
    api_key_saved: bool,
    remove_api_key: bool,
    is_new: bool,
}

impl Draft {
    fn new() -> Self {
        let profile = Profile::new();
        Self {
            id: profile.id,
            name: String::new(),
            base_url: profile.base_url,
            insecure: false,
            ca_cert_path: String::new(),
            pinned_sha256: String::new(),
            pin_confirmed: false,
            api_key: String::new(),
            api_key_saved: false,
            remove_api_key: false,
            is_new: true,
        }
    }

    fn from_profile(profile: &Profile) -> Self {
        Self {
            id: profile.id.clone(),
            name: profile.name.clone(),
            base_url: profile.base_url.clone(),
            insecure: profile.insecure,
            ca_cert_path: profile.ca_cert_path.clone().unwrap_or_default(),
            pinned_sha256: profile.pinned_sha256.clone().unwrap_or_default(),
            pin_confirmed: profile.pinned_sha256.is_some(),
            api_key: String::new(),
            api_key_saved: profile.api_key_saved,
            remove_api_key: false,
            is_new: false,
        }
    }

    fn into_profile(self) -> Profile {
        Profile {
            id: self.id,
            name: self.name,
            base_url: self.base_url,
            insecure: self.insecure,
            ca_cert_path: Some(self.ca_cert_path)
                .filter(|path| !path.trim().is_empty())
                .map(|path| path.trim().to_string()),
            pinned_sha256: Some(self.pinned_sha256)
                .filter(|fingerprint| !fingerprint.trim().is_empty())
                .map(|fingerprint| fingerprint.trim().to_string()),
            api_key_saved: self.api_key_saved,
            username: String::new(),
            last_connected: None,
        }
    }
}

fn main() {
    dioxus::LaunchBuilder::new()
        .with_cfg(
            Config::new().with_window(
                WindowBuilder::new()
                    .with_title("WireGate")
                    .with_inner_size(LogicalSize::new(1400.0, 920.0))
                    .with_min_inner_size(LogicalSize::new(960.0, 640.0)),
            ),
        )
        .launch(DesktopApp);
}

#[component]
fn DesktopApp() -> Element {
    let mut book = use_signal(ProfileBook::load);
    let mut active = use_signal(|| None::<Active>);
    let mut editor = use_signal(|| None::<Draft>);
    let mut delete_target = use_signal(|| None::<Profile>);
    let mut form_error = use_signal(|| None::<String>);
    let mut banner = use_signal(|| None::<String>);

    let mut open_new = move || {
        form_error.set(None);
        editor.set(Some(Draft::new()));
    };

    let on_save = {
        let mut book = book;
        let mut editor = editor;
        let mut form_error = form_error;
        move |draft: Draft| {
            let remove_api_key = draft.remove_api_key;
            let api_key = draft.api_key.clone();
            let mut profile = draft.into_profile();
            match profile.normalized() {
                Ok(normalized) => profile = normalized,
                Err(error) => {
                    form_error.set(Some(error));
                    return;
                }
            }
            let key_result = if api_key.trim().is_empty() {
                if remove_api_key {
                    profile.save_api_key(None)
                } else {
                    Ok(())
                }
            } else {
                profile.save_api_key(Some(&api_key))
            };
            if let Err(error) = key_result {
                form_error.set(Some(error));
                return;
            }
            let mut next = book();
            next.upsert(profile);
            if let Err(error) = next.save() {
                form_error.set(Some(error));
                return;
            }
            book.set(next);
            form_error.set(None);
            editor.set(None);
        }
    };

    let on_cancel = {
        let mut editor = editor;
        let mut form_error = form_error;
        move |_| {
            form_error.set(None);
            editor.set(None);
        }
    };

    let on_connect = {
        let mut book = book;
        let mut active = active;
        let mut banner = banner;
        move |profile: Profile| match profile.client() {
            Ok(client) => {
                let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
                let mut next = book();
                next.touch(&profile.id, timestamp);
                if let Err(error) = next.save() {
                    banner.set(Some(error));
                } else {
                    banner.set(None);
                }
                book.set(next);
                active.set(Some(Active { profile, client }));
            }
            Err(error) => banner.set(Some(error)),
        }
    };

    let mut on_delete = {
        let mut book = book;
        let mut delete_target = delete_target;
        let mut banner = banner;
        move |profile: Profile| {
            let mut next = book();
            next.remove(&profile.id);
            if let Err(error) = next.save() {
                banner.set(Some(error));
            }
            book.set(next);
            delete_target.set(None);
        }
    };

    let mut disconnect = move || active.set(None);
    let mut edit_profile = move |profile: Profile| {
        form_error.set(None);
        editor.set(Some(Draft::from_profile(&profile)));
    };
    let mut ask_delete = move |profile: Profile| delete_target.set(Some(profile));

    rsx! {
        document::Stylesheet { href: asset!("/assets/desktop.css") }
        if let Some(session) = active() {
            div { class: "desktop-root",
                header { class: "desktop-bar",
                    div { class: "desktop-bar-identity",
                        span { class: "desktop-tiny-mark", "W" }
                        div {
                            strong { "{session.profile.display_name()}" }
                            small { "{session.profile.base_url}" }
                        }
                    }
                    div { class: "desktop-bar-actions",
                        span { class: "desktop-trust-chip", "{session.profile.tls_label()}" }
                        if session.profile.api_key_saved {
                            span { class: "desktop-trust-chip", "API key" }
                        }
                        button {
                            class: "desktop-quiet-button",
                            onclick: move |_| disconnect(),
                            "Switch profile"
                        }
                    }
                }
                div { class: "desktop-app",
                    wiregate_ui::AppRoot { client: session.client.clone() }
                }
            }
        } else {
            div { class: "profile-screen",
                div { class: "profile-aurora" }
                header { class: "profile-topbar",
                    div { class: "profile-brand",
                        div { class: "profile-brand-mark", "W" }
                        div {
                            strong { "WireGate" }
                            span { "Desktop" }
                        }
                    }
                    span { class: "profile-version", "v{env!(\"CARGO_PKG_VERSION\")}" }
                }

                main { class: "profile-main",
                    section { class: "profile-hero",
                        p { class: "profile-eyebrow", "Network control plane" }
                        h1 { "Connect to your WireGuard fabric." }
                        p { class: "profile-lede",
                            "Profiles keep server endpoints, certificate trust and keyring-backed API keys separate. Every screen in the browser console is available here, served directly by your WireGate host."
                        }
                        div { class: "profile-feature-row",
                            span { "Native TLS" }
                            span { "Keyring secrets" }
                            span { "Live updates" }
                            span { "GPLv3" }
                        }
                    }

                    section { class: "profile-panel",
                        div { class: "profile-panel-head",
                            div {
                                h2 { "Saved servers" }
                                p { "Choose a server to open its dashboard." }
                            }
                            button {
                                class: "profile-primary-button",
                                onclick: move |_| open_new(),
                                span { class: "plus-glyph", "+" }
                                "New profile"
                            }
                        }

                        if let Some(message) = banner() {
                            div { class: "profile-banner error",
                                span { "{message}" }
                                button {
                                    class: "profile-dismiss",
                                    onclick: move |_| banner.set(None),
                                    "Dismiss"
                                }
                            }
                        }

                        if book().profiles.is_empty() {
                            div { class: "profile-empty",
                                div { class: "profile-empty-glyph", "W" }
                                h3 { "No servers yet" }
                                p {
                                    "Add the address of a WireGate server. A self-signed certificate can be trusted with a CA file, without disabling verification for everything else."
                                }
                                button {
                                    class: "profile-primary-button",
                                    onclick: move |_| open_new(),
                                    "Add your first server"
                                }
                            }
                        } else {
                            div { class: "profile-grid",
                                for profile in book().profiles.iter().cloned() {
                                    {
                                        let card = profile.clone();
                                        let edit = profile.clone();
                                        let delete = profile.clone();
                                        let pick = profile.clone();
                                        let mut on_connect = on_connect;
                                        let mut edit_profile = edit_profile;
                                        let mut ask_delete = ask_delete;
                                        let selected = book().selected.as_deref() == Some(profile.id.as_str());
                                        rsx! {
                                            article {
                                                key: "{profile.id}",
                                                class: if selected { "profile-card selected" } else { "profile-card" },
                                                onclick: move |_| on_connect(pick.clone()),
                                                div { class: "profile-card-top",
                                                    div { class: "profile-avatar",
                                                        "{profile.display_name().chars().next().unwrap_or('W').to_uppercase()}"
                                                    }
                                                    div { class: "profile-card-title",
                                                        h3 { "{profile.display_name()}" }
                                                        p { "{profile.base_url}" }
                                                    }
                                                    span {
                                                        class: if profile.insecure { "profile-status warning" } else { "profile-status" },
                                                        "{profile.tls_label()}"
                                                    }
                                                }
                                                div { class: "profile-meta",
                                                    span { "Host {profile.host()}" }
                                                    if profile.api_key_saved {
                                                        span { "API key stored" }
                                                    } else {
                                                        span { "Interactive login" }
                                                    }
                                                    if let Some(last) = profile.last_connected.clone() {
                                                        span { "Last used {last}" }
                                                    }
                                                }
                                                div { class: "profile-card-foot",
                                                    button {
                                                        class: "profile-open-button",
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            on_connect(card.clone());
                                                        },
                                                        "Open dashboard"
                                                    }
                                                    div { class: "profile-card-tools",
                                                        button {
                                                            class: "profile-text-button",
                                                            onclick: move |event| {
                                                                event.stop_propagation();
                                                                edit_profile(edit.clone());
                                                            },
                                                            "Edit"
                                                        }
                                                        button {
                                                            class: "profile-text-button danger",
                                                            onclick: move |event| {
                                                                event.stop_propagation();
                                                                ask_delete(delete.clone());
                                                            },
                                                            "Delete"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "profile-storage-note",
                            span { "Profiles" }
                            code {
                                "{profiles::store_path().unwrap_or_else(|| PathBuf::from(\"unavailable\")).display()}"
                            }
                            span { "API keys are stored in the operating system keyring." }
                        }
                    }
                }

                footer { class: "profile-footer",
                    span { "WireGate Desktop" }
                    span { "Talks directly to your self-hosted server over HTTPS and WSS." }
                }
            }
        }

        if let Some(draft) = editor() {
            ProfileEditor {
                initial: draft,
                on_save,
                on_cancel,
            }
        }

        if let Some(profile) = delete_target() {
            div { class: "profile-modal-backdrop",
                div { class: "profile-modal danger-modal",
                    h2 { "Delete profile?" }
                    p {
                        "This removes "
                        strong { "{profile.display_name()}" }
                        " and its keyring entry from this computer. The server and its configurations are not touched."
                    }
                    div { class: "profile-modal-actions",
                        button {
                            class: "profile-quiet-button",
                            onclick: move |_| delete_target.set(None),
                            "Cancel"
                        }
                        button {
                            class: "profile-danger-button",
                            onclick: move |_| on_delete(profile.clone()),
                            "Delete profile"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ProfileEditor(
    initial: Draft,
    on_save: EventHandler<Draft>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut name = use_signal(|| initial.name.clone());
    let mut base_url = use_signal(|| initial.base_url.clone());
    let mut insecure = use_signal(|| initial.insecure);
    let mut ca_path = use_signal(|| initial.ca_cert_path.clone());
    let mut pinned = use_signal(|| initial.pinned_sha256.clone());
    let mut pin_confirmed = use_signal(|| initial.pin_confirmed);
    let mut probing = use_signal(|| false);
    let mut api_key = use_signal(String::new);
    let mut remove_api_key = use_signal(|| initial.remove_api_key);
    let mut local_error = use_signal(|| None::<String>);
    let api_key_saved = initial.api_key_saved;
    let editing = !initial.is_new;

    let browse = {
        let mut ca_path = ca_path;
        let mut pinned = pinned;
        let mut insecure = insecure;
        let mut pin_confirmed = pin_confirmed;
        move |_| {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("PEM certificates", &["pem", "crt", "cer"])
                .pick_file()
            {
                ca_path.set(path.display().to_string());
                pinned.set(String::new());
                pin_confirmed.set(false);
                insecure.set(false);
            }
        }
    };

    let forget_pin = {
        let mut pinned = pinned;
        let mut pin_confirmed = pin_confirmed;
        move |_| {
            pinned.set(String::new());
            pin_confirmed.set(false);
        }
    };

    let fetch_pin = {
        let mut pinned = pinned;
        let mut pin_confirmed = pin_confirmed;
        let mut probing = probing;
        let mut local_error = local_error;
        let mut ca_path = ca_path;
        move |_| {
            let url = base_url();
            if !url.trim_start().starts_with("https://") {
                local_error.set(Some(
                    "Use an https:// server URL before fetching a certificate".into(),
                ));
                return;
            }
            probing.set(true);
            local_error.set(None);
            spawn(async move {
                match wiregate_client::probe_tls_fingerprint(&url).await {
                    Ok(fingerprint) => {
                        pinned.set(fingerprint);
                        pin_confirmed.set(false);
                        ca_path.set(String::new());
                    }
                    Err(error) => local_error.set(Some(error.message())),
                }
                probing.set(false);
            });
        }
    };

    let submit = {
        let mut local_error = local_error;
        let mut pinned = pinned;
        let mut pin_confirmed = pin_confirmed;
        move |_| {
            if !pinned().trim().is_empty() && !pin_confirmed() {
                local_error.set(Some(
                    "Confirm the certificate fingerprint before saving".into(),
                ));
                return;
            }
            if name().trim().is_empty() {
                local_error.set(Some("Give this profile a name".into()));
                return;
            }
            let draft = Draft {
                id: initial.id.clone(),
                name: name(),
                base_url: base_url(),
                insecure: insecure(),
                ca_cert_path: ca_path(),
                pinned_sha256: pinned(),
                pin_confirmed: pin_confirmed(),
                api_key: api_key(),
                api_key_saved,
                remove_api_key: remove_api_key(),
                is_new: initial.is_new,
            };
            local_error.set(None);
            on_save.call(draft);
        }
    };

    rsx! {
        div { class: "profile-modal-backdrop",
            div { class: "profile-modal",
                div { class: "profile-modal-head",
                    div {
                        p { class: "profile-eyebrow", if editing { "Edit server" } else { "New server" } }
                        h2 { "Connection profile" }
                    }
                    button {
                        class: "profile-icon-button",
                        onclick: move |_| on_cancel.call(()),
                        "Close"
                    }
                }

                if let Some(error) = local_error() {
                    div { class: "profile-banner error", "{error}" }
                }

                div { class: "profile-form",
                    label { class: "profile-field",
                        span { "Profile name" }
                        input {
                            r#type: "text",
                            placeholder: "Home lab",
                            autofocus: true,
                            value: "{name}",
                            oninput: move |event| name.set(event.value()),
                        }
                    }
                    label { class: "profile-field",
                        span { "Server URL" }
                        input {
                            r#type: "url",
                            placeholder: "https://wiregate.example.com",
                            value: "{base_url}",
                            oninput: move |event| base_url.set(event.value()),
                        }
                        small { "Include the port if it is not 443. A path prefix is supported for reverse proxies." }
                    }

                    div { class: "profile-field",
                        span { "TLS trust" }
                        div { class: "profile-ca-row",
                            input {
                                r#type: "text",
                                placeholder: "System roots, or a CA file",
                                value: "{ca_path}",
                                oninput: move |event| ca_path.set(event.value()),
                            }
                            button {
                                class: "profile-quiet-button",
                                r#type: "button",
                                onclick: browse,
                                "Choose CA"
                            }
                            button {
                                class: "profile-quiet-button",
                                r#type: "button",
                                disabled: probing(),
                                onclick: fetch_pin,
                                if probing() { "Reading…" } else { "Pin certificate" }
                            }
                        }
                        small {
                            "Self-signed server? Import its CA, or pin the certificate fingerprint shown by the server."
                        }
                    }

                    if !pinned().trim().is_empty() {
                        div { class: "profile-pin",
                            div { class: "profile-pin-head",
                                span { "Trust-on-first-use" }
                                button {
                                    class: "profile-text-button",
                                    r#type: "button",
                                    onclick: forget_pin,
                                    "Forget"
                                }
                            }
                            code { "{pinned}" }
                            label { class: "profile-toggle compact",
                                input {
                                    r#type: "checkbox",
                                    checked: pin_confirmed(),
                                    onchange: move |event| pin_confirmed.set(event.checked()),
                                }
                                span { "I compared this SHA-256 fingerprint with the server and trust it" }
                            }
                        }
                    }

                    label { class: "profile-toggle",
                        input {
                            r#type: "checkbox",
                            checked: insecure(),
                            onchange: move |event| {
                                let value = event.checked();
                                insecure.set(value);
                                if value {
                                    ca_path.set(String::new());
                                    pinned.set(String::new());
                                    pin_confirmed.set(false);
                                }
                            },
                        }
                        span { "Accept any certificate for this server" }
                        small { "Only for disposable lab hosts. Traffic stays encrypted but the server identity is not verified." }
                    }
                    if insecure() {
                        div { class: "profile-warning",
                            "Certificate and hostname verification are disabled for this profile."
                        }
                    }

                    div { class: "profile-field",
                        span { "API key (optional)" }
                        input {
                            r#type: "password",
                            placeholder: if api_key_saved { "Stored key — leave blank to keep" } else { "Paste an API key to skip the login form" },
                            autocomplete: "off",
                            value: "{api_key}",
                            oninput: move |event| api_key.set(event.value()),
                        }
                        small { "Stored in the OS keyring, never in profiles.json. Interactive cookie login still works without a key." }
                        if api_key_saved {
                            label { class: "profile-toggle compact",
                                input {
                                    r#type: "checkbox",
                                    checked: remove_api_key(),
                                    onchange: move |event| remove_api_key.set(event.checked()),
                                }
                                span { "Remove the stored API key" }
                            }
                        }
                    }
                }

                div { class: "profile-modal-actions",
                    button {
                        class: "profile-quiet-button",
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                    button {
                        class: "profile-primary-button",
                        onclick: submit,
                        "Save profile"
                    }
                }
            }
        }
    }
}
