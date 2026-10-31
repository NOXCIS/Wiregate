// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use crate::components::MatrixRain;
use crate::router::Route;

#[component]
pub fn ErrorPage(code: i32) -> Element {
    let navigator = navigator();
    let flag = asset!("/assets/img/noxcis-flag.svg");
    let (title, subtitle, button, card_title, card_text, tips) = match code {
        401 => (
            "401 Unauthorized Access",
            "You need to authenticate to access this resource",
            "login",
            "Authentication Required",
            "This resource requires valid authentication credentials. Please log in to continue.",
            vec![
                "Check your login credentials",
                "Ensure your session hasn't expired",
                "Contact support if issues persist",
            ],
        ),
        403 => (
            "403 Access Forbidden",
            "You don't have permission to access this resource",
            "admin",
            "Access Denied",
            "This resource requires specific permissions that your account doesn't have.",
            vec![
                "Check if you're logged in with the correct account",
                "Verify your user role has the required permissions",
                "Contact your administrator for access",
            ],
        ),
        429 => (
            "429 Too Many Requests",
            "You've exceeded the rate limit. Please slow down.",
            "retry",
            "Rate Limit Exceeded",
            "You've made too many requests in a short period. Please wait before trying again.",
            vec![
                "Wait a few moments before retrying",
                "Reduce the frequency of your requests",
                "Contact support if this persists",
            ],
        ),
        _ => ("404 You're Lost", "", "", "", "", Vec::new()),
    };

    let go_back = EventHandler::new(move |_: ()| {
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(window) = web_sys::window() {
                if window
                    .history()
                    .map(|history| history.length().unwrap_or(0))
                    .unwrap_or(0)
                    > 1
                {
                    let _ = window.history().and_then(|history| history.back());
                    return;
                }
            }
        }
        navigator.push(Route::ConfigList {});
    });
    let go_home = EventHandler::new(move |_: ()| {
        navigator.push(Route::ConfigList {});
    });
    let retry = EventHandler::new(move |_: ()| {
        #[cfg(target_arch = "wasm32")]
        if let Some(window) = web_sys::window() {
            let _ = window.location().reload();
        }
    });

    rsx! {
        div { class: "container-fluid d-flex align-items-center justify-content-center min-vh-100 position-relative error-page-root",
            MatrixRain { id: format!("matrix-rain-error-{code}"), opacity: 0.5 }
            div { class: "text-center error-content",
                div { class: "error-code mb-4",
                    img { src: flag, alt: "Noxcis Flag", class: "flag-image mb-3" }
                }
                div { class: "error-message mb-4",
                    h2 { class: "h3 mb-3", "{title}" }
                    if !subtitle.is_empty() {
                        p { class: "mb-0", "{subtitle}" }
                    }
                }
                div { class: "error-actions",
                    button {
                        class: "btn btn-outline-secondary btn-lg me-3",
                        r#type: "button",
                        onclick: move |_| go_home.call(()),
                        i { class: "bi bi-house-door me-2" }
                        "Go Home"
                    }
                    button {
                        class: "btn btn-outline-secondary btn-lg",
                        r#type: "button",
                        onclick: move |_| go_back.call(()),
                        i { class: "bi bi-arrow-left me-2" }
                        "Go Back"
                    }
                    if button == "login" {
                        Link { to: Route::SignIn {}, class: "btn btn-primary btn-lg ms-3",
                            i { class: "bi bi-lock me-2" }
                            "Login"
                        }
                    } else if button == "admin" {
                        a {
                            class: "btn btn-warning btn-lg ms-3",
                            href: "https://github.com/NOXCIS/Wiregate/issues",
                            target: "_blank",
                            rel: "noreferrer",
                            i { class: "bi bi-shield-exclamation me-2" }
                            "Contact Admin"
                        }
                    } else if button == "retry" {
                        button {
                            class: "btn btn-info btn-lg ms-3",
                            r#type: "button",
                            onclick: move |_| retry.call(()),
                            i { class: "bi bi-arrow-clockwise me-2" }
                            "Try Again"
                        }
                    }
                }
                if !card_title.is_empty() {
                    div { class: "mt-5",
                        div { class: "row justify-content-center",
                            div { class: "col-md-8",
                                div { class: "card border-0 shadow-sm",
                                    div { class: "card-body",
                                        h5 { class: "card-title", "{card_title}" }
                                        p { class: "card-text", "{card_text}" }
                                        ul { class: "list-unstyled",
                                            for tip in tips {
                                                li {
                                                    i { class: "bi bi-check-circle text-success me-2" }
                                                    "{tip}"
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
