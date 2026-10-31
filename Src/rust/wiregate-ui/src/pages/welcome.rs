// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;
use serde_json::json;

use crate::api;
use crate::auth::{use_api, use_auth, SessionState};
use crate::components::QrCodeImage;
use crate::i18n::use_i18n;
use crate::router::Route;
use crate::toast::use_toasts;

#[component]
pub fn WelcomePage() -> Element {
    let api = use_api();
    let auth = use_auth();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let navigator = navigator();
    let theme = (auth.theme)();

    let initial_username = (auth.username)();
    let mut username = use_signal(|| initial_username.clone());
    let mut password = use_signal(String::new);
    let mut repeat = use_signal(String::new);
    let busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);

    use_effect(move || {
        if matches!((auth.state)(), SessionState::Authenticated) {
            navigator.replace(Route::ConfigList {});
        }
        if matches!(
            (auth.state)(),
            SessionState::Anonymous | SessionState::Loading
        ) {
            navigator.replace(Route::SignIn {});
        }
    });

    let password_ok = password.read().len() >= 8;
    let matches = password() == repeat();
    let valid = !username.read().trim().is_empty() && password_ok && matches && !*busy.read();

    let submit = EventHandler::new(move |_: ()| {
        if !valid {
            if !password_ok {
                error.set(Some(i18n.tr("Password must be at least 8 characters long")));
            } else if !matches {
                error.set(Some(i18n.tr("Passwords do not match")));
            } else {
                error.set(Some(i18n.tr("Username cannot be empty")));
            }
            return;
        }
        let payload = json!({
            "username": username.read().trim(),
            "newPassword": password.read().clone(),
            "repeatNewPassword": repeat.read().clone(),
            "enable_totp": true,
        });
        let mut busy = busy;
        let mut error = error;
        let toasts = toasts;
        let api = api.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api.post(api::WELCOME_FINISH, payload).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        busy.set(false);
                        navigator.replace(Route::TotpSetup {});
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
        div {
            class: "container-fluid login-container-fluid d-flex main pt-5 overflow-scroll",
            "data-bs-theme": "{theme}",
            div { class: "m-auto text-body", style: "width: 500px;",
                span { class: "dashboardLogo display-4",
                    {i18n.tr("Nice to meet you!")}
                }
                p { class: "mb-5",
                    {i18n.tr("Please fill in the following fields to finish setup")}
                    " 😊"
                }
                div {
                    h3 { {i18n.tr("Create an account")} }
                    if let Some(message) = error() {
                        div { class: "alert alert-danger", "{message}" }
                    }
                    div { class: "d-flex flex-column gap-3",
                        form {
                            id: "createAccount",
                            class: "d-flex flex-column gap-2",
                            onsubmit: move |event| {
                                event.prevent_default();
                                submit.call(());
                            },
                            div { class: "form-group text-body",
                                label { class: "mb-1 text-muted", r#for: "username",
                                    small { {i18n.tr("Enter an username you like")} }
                                }
                                input {
                                    r#type: "text",
                                    autocomplete: "username",
                                    class: "form-control",
                                    id: "username",
                                    name: "username",
                                    required: true,
                                    value: "{username}",
                                    oninput: move |event| username.set(event.value()),
                                }
                            }
                            div { class: "form-group text-body",
                                label { class: "mb-1 text-muted", r#for: "password",
                                    small {
                                        {i18n.tr("Enter a password")}
                                        code {
                                            {i18n.tr("(At least 8 characters and make sure is strong enough!)")}
                                        }
                                    }
                                }
                                input {
                                    r#type: "password",
                                    autocomplete: "new-password",
                                    class: "form-control",
                                    id: "password",
                                    name: "password",
                                    required: true,
                                    value: "{password}",
                                    oninput: move |event| password.set(event.value()),
                                }
                            }
                            div { class: "form-group text-body",
                                label { class: "mb-1 text-muted", r#for: "confirmPassword",
                                    small { {i18n.tr("Confirm password")} }
                                }
                                input {
                                    r#type: "password",
                                    autocomplete: "confirm-new-password",
                                    class: if !repeat.read().is_empty() && !matches {
                                        "form-control is-invalid"
                                    } else {
                                        "form-control"
                                    },
                                    id: "confirmPassword",
                                    name: "confirmPassword",
                                    required: true,
                                    value: "{repeat}",
                                    oninput: move |event| repeat.set(event.value()),
                                }
                                if !repeat.read().is_empty() && !matches {
                                    div { class: "invalid-feedback",
                                        {i18n.tr("Passwords do not match")}
                                    }
                                }
                            }
                            button {
                                class: "btn btn-dark btn-lg mb-5 d-flex btn-brand shadow align-items-center",
                                r#type: "submit",
                                disabled: !valid || *busy.read(),
                                if !*busy.read() {
                                    span { class: "d-flex align-items-center w-100",
                                        {i18n.tr("Next")}
                                        i { class: "bi bi-chevron-right ms-auto" }
                                    }
                                } else {
                                    span { class: "d-flex align-items-center w-100",
                                        {i18n.tr("Saving...")}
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
            }
        }
    }
}

#[component]
pub fn TotpSetupPage() -> Element {
    let api = use_api();
    let auth = use_auth();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let navigator = navigator();
    let theme = (auth.theme)();

    let link = use_signal(|| Option::<String>::None);
    let loaded = use_signal(|| false);
    let mut code = use_signal(String::new);
    let verified = use_signal(|| false);
    let busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api_load = api_load.clone();
        async move {
            let mut link = link;
            let mut loaded = loaded;
            let mut error = error;
            match api_load.get(api::WELCOME_TOTP_LINK).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) => link.set(data.as_str().map(str::to_string)),
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loaded.set(true);
        }
    });

    let auth_skip = auth.clone();
    let complete = EventHandler::new(move |_: ()| {
        let mut busy = busy;
        let mut error = error;
        let toasts = toasts;
        let mut auth = auth_skip.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match auth.refresh_dashboard().await {
                Ok(_) => {
                    let state = auth.detect_state();
                    auth.state.set(state);
                    busy.set(false);
                    navigator.replace(Route::ConfigList {});
                }
                Err(message) => {
                    busy.set(false);
                    error.set(Some(message.clone()));
                    toasts.danger(message);
                }
            }
        });
    });

    let auth_verify = auth.clone();
    let api_verify = api.clone();
    let verify = EventHandler::new(move |_: ()| {
        let value = code.read().trim().to_string();
        if value.len() != 6 {
            error.set(Some(
                i18n.tr("Enter the six digit code from your authenticator"),
            ));
            return;
        }
        let mut busy = busy;
        let mut error = error;
        let mut verified = verified;
        let toasts = toasts;
        let mut auth = auth_verify.clone();
        let api_verify = api_verify.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api_verify
                .post(api::WELCOME_VERIFY_TOTP, json!({ "totp": value }))
                .await
            {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(data) if data.as_bool().unwrap_or(false) => {
                        match auth.refresh_dashboard().await {
                            Ok(_) => {
                                let state = auth.detect_state();
                                auth.state.set(state);
                                verified.set(true);
                                busy.set(false);
                                toasts.success("Two-factor authentication enabled".to_string());
                                navigator.replace(Route::ConfigList {});
                            }
                            Err(message) => {
                                busy.set(false);
                                error.set(Some(message.clone()));
                                toasts.danger(message);
                            }
                        }
                    }
                    Ok(_) => {
                        busy.set(false);
                        let message = i18n
                            .tr("That code is invalid. Check your authenticator and try again.");
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                    Err(message) => {
                        busy.set(false);
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                },
                Err(api_error) => {
                    busy.set(false);
                    let message = api_error.message();
                    error.set(Some(message.clone()));
                    toasts.danger(message);
                }
            }
        });
    });

    let api_reset = api.clone();
    let reset = EventHandler::new(move |_: ()| {
        let mut error = error;
        let toasts = toasts;
        let api_reset = api_reset.clone();
        spawn(async move {
            match api_reset.get(api::RESET_MFA).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(_) => {
                        let mut link = link;
                        let mut loaded = loaded;
                        let mut error = error;
                        link.set(None);
                        loaded.set(false);
                        match api_reset.get(api::WELCOME_TOTP_LINK).await {
                            Ok(envelope) => match api::envelope(envelope) {
                                Ok(data) => link.set(data.as_str().map(str::to_string)),
                                Err(message) => error.set(Some(message)),
                            },
                            Err(api_error) => error.set(Some(api_error.message())),
                        }
                        loaded.set(true);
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
        });
    });

    rsx! {
        div {
            class: "container-fluid login-container-fluid d-flex main pt-5 overflow-scroll",
            "data-bs-theme": "{theme}",
            div { class: "m-auto text-body", style: "width: 500px;",
                div { class: "d-flex flex-column",
                    div {
                        h1 { class: "dashboardLogo display-4",
                            {i18n.tr("Multi-Factor Authentication (MFA)")}
                        }
                        p { class: "mb-2",
                            small { class: "text-muted",
                                {i18n.tr("1. Please scan the following QR Code to generate TOTP with your choice of authenticator")}
                            }
                        }
                        if !*loaded.read() {
                            div { class: "text-center py-4",
                                div { class: "spinner-border", role: "status" }
                            }
                        } else if let Some(uri) = link() {
                            div { class: "mb-2",
                                QrCodeImage { text: uri.clone(), size: 240 }
                            }
                            div { class: "p-3 bg-body-secondary rounded-3 border mb-3",
                                p { class: "text-muted mb-0",
                                    small { {i18n.tr("Or you can click the link below:")} }
                                }
                                a { href: "{uri}",
                                    code { style: "line-break: anywhere;", "{uri}" }
                                }
                            }
                            label { class: "mb-2", r#for: "totp",
                                small { class: "text-muted",
                                    {i18n.tr("2. Enter the TOTP generated by your authenticator to verify")}
                                }
                            }
                            div { class: "form-group mb-2",
                                input {
                                    class: if error().is_some() {
                                        "form-control text-center totp is-invalid"
                                    } else {
                                        "form-control text-center totp"
                                    },
                                    id: "totp",
                                    maxlength: "6",
                                    r#type: "text",
                                    inputmode: "numeric",
                                    autocomplete: "one-time-code",
                                    value: "{code}",
                                    disabled: *verified.read() || *busy.read(),
                                    oninput: move |event| {
                                        code.set(event.value());
                                        if error().is_some() { error.set(None); }
                                    },
                                }
                                if let Some(message) = error() {
                                    div { class: "invalid-feedback", "{message}" }
                                }
                                if *verified.read() {
                                    div { class: "valid-feedback", {i18n.tr("TOTP verified!")} }
                                }
                            }
                            button {
                                class: "btn btn-dark btn-lg d-flex btn-brand shadow align-items-center flex-grow-1 rounded-3",
                                disabled: *busy.read() || code.read().len() != 6,
                                onclick: move |_| verify.call(()),
                                if *busy.read() {
                                    span { class: "d-flex align-items-center w-100",
                                        {i18n.tr("Verifying...")}
                                        span { class: "spinner-border ms-auto spinner-border-sm", role: "status" }
                                    }
                                } else {
                                    span { class: "d-flex align-items-center w-100",
                                        {i18n.tr("Verify")}
                                        i { class: "bi bi-shield-check ms-auto" }
                                    }
                                }
                            }
                        } else {
                            div { class: "alert alert-danger",
                                {i18n.tr("Unable to generate a two-factor secret.")}
                            }
                        }
                    }
                    hr { }
                    div { class: "d-flex gap-3 mt-5 flex-column",
                        button {
                            class: "btn bg-secondary-subtle text-secondary-emphasis rounded-3 flex-grow-1 btn-lg border border-1 border-secondary-subtle shadow d-flex",
                            disabled: *busy.read(),
                            onclick: move |_| complete.call(()),
                            {i18n.tr("I don't need MFA")}
                            i { class: "bi bi-chevron-right ms-auto" }
                        }
                        button {
                            class: "btn btn-dark btn-lg d-flex btn-brand shadow align-items-center flex-grow-1 rounded-3",
                            onclick: move |_| reset.call(()),
                            {i18n.tr("Reset secret")}
                            i { class: "bi bi-arrow-clockwise ms-auto" }
                        }
                    }
                }
            }
        }
    }
}
