// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use crate::api;
use crate::auth::{use_api, use_auth, LoginOutcome, SessionState};
use crate::components::MatrixRain;
use crate::i18n::use_i18n;
use crate::router::Route;
use crate::toast::use_toasts;
use crate::use_services;

#[component]
pub fn SignInPage() -> Element {
    let api = use_api();
    let services = use_services();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let auth = use_auth();
    let navigator = navigator();

    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut totp = use_signal(String::new);
    let needs_totp = use_signal(|| false);
    let busy = use_signal(|| false);
    let error = use_signal(|| Option::<String>::None);
    let mut invalid = use_signal(|| false);
    let mut show_password = use_signal(|| false);
    let mut theme = use_signal(|| "dark".to_string());

    let api_theme = api.clone();
    use_future(move || {
        let api_theme = api_theme.clone();
        let services = services.clone();
        async move {
            if let Ok(envelope) = api_theme.get(api::DASHBOARD_THEME).await {
                if let Some(value) = envelope.data.as_ref().and_then(|value| value.as_str()) {
                    if !value.is_empty() {
                        theme.set(value.to_string());
                        services.platform.set_theme(value);
                    }
                }
            }
        }
    });

    let session = (auth.state)();
    use_effect(move || match (auth.state)() {
        SessionState::Authenticated => {
            navigator.replace(Route::ConfigList {});
        }
        SessionState::Setup => {
            navigator.replace(Route::Welcome {});
        }
        _ => {}
    });

    let can_submit = !*busy.read()
        && !username.read().trim().is_empty()
        && !password.read().is_empty()
        && (!*needs_totp.read() || !totp.read().trim().is_empty());

    let submit = EventHandler::new(move |_: ()| {
        if !can_submit {
            return;
        }
        let username = username.read().trim().to_string();
        let password = password.read().clone();
        let code = totp.read().trim().to_string();
        let mut auth = auth.clone();
        let mut busy = busy;
        let mut error = error;
        let mut invalid = invalid;
        let mut needs_totp = needs_totp;
        let toasts = toasts;
        busy.set(true);
        error.set(None);
        invalid.set(false);
        spawn(async move {
            match auth.sign_in(username, password, code).await {
                Ok(LoginOutcome::Authenticated) => {
                    busy.set(false);
                    navigator.replace(Route::ConfigList {});
                }
                Ok(LoginOutcome::Setup) => {
                    busy.set(false);
                    navigator.replace(Route::Welcome {});
                }
                Ok(LoginOutcome::NeedsTotp) => {
                    busy.set(false);
                    needs_totp.set(true);
                }
                Err(message) => {
                    busy.set(false);
                    invalid.set(true);
                    toasts.danger(message.clone());
                    error.set(Some(message));
                }
            }
        });
    });

    if matches!(session, SessionState::Loading) {
        return rsx! {
            div { class: "app-loading",
                div { class: "spinner-border text-light", role: "status" }
                p { class: "mb-0", {i18n.tr("Checking session…")} }
            }
        };
    }

    rsx! {
        div {
            class: "container-fluid login-container-fluid d-flex main flex-column py-4 text-body h-100",
            style: "overflow-y: scroll;",
            "data-bs-theme": "{theme}",
            MatrixRain { id: "matrix-rain".to_string(), opacity: 0.5 }
            div { class: "login-box m-auto",
                div { class: "m-auto", style: "width: 700px;",
                    span { class: "dashboardLogo display-3",
                        strong { "WireGate" }
                    }
                    if let Some(message) = error() {
                        div { class: "alert alert-danger mt-2 mb-0", role: "alert", "{message}" }
                    }
                    form {
                        class: "mt-3",
                        onsubmit: move |event| {
                            event.prevent_default();
                            submit.call(());
                        },
                        div { class: "form-floating mb-2",
                            input {
                                r#type: "text",
                                id: "username",
                                name: "username",
                                class: if invalid() { "form-control rounded-3 is-invalid" } else { "form-control rounded-3" },
                                placeholder: "Username",
                                autocomplete: "username",
                                autofocus: true,
                                required: true,
                                disabled: *busy.read(),
                                value: "{username}",
                                oninput: move |event| {
                                    if invalid() { invalid.set(false); }
                                    username.set(event.value());
                                },
                            }
                            label { class: "login-badges d-flex", r#for: "username",
                                i { class: "bi bi-person-circle me-2" }
                                {i18n.tr("Username")}
                            }
                        }
                        div { class: "form-floating mb-2 position-relative",
                            input {
                                r#type: if *show_password.read() { "text" } else { "password" },
                                id: "password",
                                class: if invalid() { "form-control rounded-3 is-invalid" } else { "form-control rounded-3" },
                                placeholder: "Password",
                                autocomplete: "current-password",
                                required: true,
                                disabled: *busy.read(),
                                value: "{password}",
                                oninput: move |event| {
                                    if invalid() { invalid.set(false); }
                                    password.set(event.value());
                                },
                            }
                            label { class: "login-badges d-flex", r#for: "password",
                                i { class: "bi bi-key-fill me-2" }
                                {i18n.tr("Password")}
                            }
                            button {
                                r#type: "button",
                                class: "btn btn-link position-absolute top-50 end-0 translate-middle-y text-body-secondary pe-3 border-0",
                                style: "z-index: 5;",
                                aria_label: if *show_password.read() { "Hide password" } else { "Show password" },
                                title: if *show_password.read() { "Hide password" } else { "Show password" },
                                onclick: move |_| show_password.set(!show_password()),
                                i {
                                    class: if *show_password.read() {
                                        "bi bi-eye-slash-fill"
                                    } else {
                                        "bi bi-eye-fill"
                                    }
                                }
                            }
                        }
                        if *needs_totp.read() {
                            div { class: "form-floating mb-2",
                                input {
                                    r#type: "text",
                                    id: "totp",
                                    class: "form-control rounded-3",
                                    placeholder: "totp",
                                    required: true,
                                    disabled: *busy.read(),
                                    maxlength: "6",
                                    inputmode: "numeric",
                                    autocomplete: "one-time-code",
                                    value: "{totp}",
                                    oninput: move |event| totp.set(event.value()),
                                }
                                label { class: "login-badges d-flex", r#for: "totp",
                                    i { class: "bi bi-lock-fill me-2" }
                                    {i18n.tr("OTP from your authenticator")}
                                }
                            }
                        }
                        button {
                            class: "btn btn-lg btn-dark ms-auto mt-5 w-100 d-flex btn-brand signInBtn rounded-3",
                            r#type: "submit",
                            disabled: *busy.read() || !can_submit,
                            if !*busy.read() {
                                span { class: "d-flex w-100",
                                    {i18n.tr("Sign In")}
                                    i { class: "ms-auto bi bi-chevron-right" }
                                }
                            } else {
                                span { class: "d-flex w-100 align-items-center",
                                    {i18n.tr("Signing In...")}
                                    span {
                                        class: "spinner-border ms-auto spinner-border-sm",
                                        role: "status",
                                    }
                                }
                            }
                        }
                    }
                }
            }
            small { class: "text-primary pb-3 d-block w-100 text-center mt-3",
                a {
                    href: "https://github.com/NOXCIS/Wiregate",
                    target: "_blank",
                    rel: "noreferrer",
                    style: "color: #4a4a4a;",
                    strong { "WireGate" }
                }
                span { style: "color: #4a4a4a;", " | " }
                Link { to: Route::Privacy {}, style: "color: #4a4a4a; text-decoration: none;",
                    {i18n.tr("Privacy Policy")}
                }
            }
        }
    }
}
