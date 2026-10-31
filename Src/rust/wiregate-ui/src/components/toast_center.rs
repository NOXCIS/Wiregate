// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use crate::toast::{Toast, ToastKind, Toasts};

#[component]
pub fn ToastCenter() -> Element {
    let toasts = use_context::<Toasts>();
    let items = toasts.items.read();
    rsx! {
        div { class: "messageCentre text-body position-fixed d-flex",
            div { class: "position-relative flex-sm-grow-0 flex-grow-1 d-flex align-items-end ms-sm-auto flex-column gap-2",
                for toast in items.iter().rev() {
                    MessageCard { key: "{toast.id}", toast: toast.clone(), toasts }
                }
            }
        }
    }
}

#[component]
fn MessageCard(toast: Toast, toasts: Toasts) -> Element {
    let mut hovered = use_signal(|| false);
    let id = toast.id;
    let kind = toast.kind;
    let kind_class = match kind {
        ToastKind::Success => "text-bg-success",
        ToastKind::Danger => "text-bg-danger",
        ToastKind::Warning => "text-bg-warning",
        ToastKind::Info => "",
    };

    use_future(move || async move {
        // The original message cards dismiss after three seconds, pausing
        // while the pointer is over the card.
        let mut elapsed = 0_u64;
        loop {
            crate::platform::sleep_ms(250).await;
            if !(toasts.items)().iter().any(|item| item.id == id) {
                break;
            }
            if *hovered.read() {
                continue;
            }
            elapsed += 250;
            if elapsed >= 3_000 {
                toasts.dismiss(id);
                break;
            }
        }
    });

    rsx! {
        div {
            class: "card shadow rounded-3 position-relative message ms-auto",
            onmouseenter: move |_| hovered.set(true),
            onmouseleave: move |_| hovered.set(false),
            div { class: "card-header {kind_class}",
                if *hovered.read() {
                    small {
                        class: "d-block mx-auto w-100 text-center cursor-pointer",
                        onclick: move |_| toasts.dismiss(id),
                        i { class: "bi bi-x-lg me-2" }
                        "Dismiss"
                    }
                } else {
                    div { class: "d-flex",
                        small { class: "fw-bold d-block text-uppercase", "From Server" }
                        small { class: "ms-auto", "{clock_label()}" }
                    }
                }
            }
            div { class: "card-body d-flex align-items-center gap-3",
                div { "{toast.message}" }
            }
        }
    }
}

fn clock_label() -> String {
    let millis = crate::now_millis();
    let seconds = (millis / 1000.0) as u64 % 86_400;
    let hours = seconds / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let suffix = if hours >= 12 { "PM" } else { "AM" };
    let hour = match hours % 12 {
        0 => 12,
        value => value,
    };
    format!("{hour:02}:{minutes:02} {suffix}")
}
