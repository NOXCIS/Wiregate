// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

use super::Button;

/// Modal shell matching `peerSettingContainer` / `dashboardModal` from the
/// original Vue components.
#[component]
pub fn Modal(
    title: String,
    open: Signal<bool>,
    children: Element,
    #[props(default = false)] wide: bool,
    #[props(default = "".to_string())] subtitle: String,
) -> Element {
    let mut open_signal = open;
    if !open() {
        return rsx! {};
    }
    let width = if wide { "1000px" } else { "800px" };
    rsx! {
        div {
            class: "peerSettingContainer w-100 h-100 position-absolute top-0 start-0 overflow-y-scroll",
            onclick: move |_| open_signal.set(false),
            div { class: "container d-flex h-100 w-100",
                div {
                    class: "m-auto modal-dialog-centered dashboardModal",
                    style: "width: {width}; max-width: calc(100% - 1.5rem);",
                    onclick: move |event| event.stop_propagation(),
                    div { class: "card rounded-3 shadow flex-grow-1",
                        div { class: "card-header bg-transparent d-flex align-items-center gap-2 border-0 p-4",
                            div {
                                h4 { class: "mb-0", "{title}" }
                                if !subtitle.is_empty() {
                                    small { class: "text-muted", "{subtitle}" }
                                }
                            }
                            button {
                                r#type: "button",
                                class: "btn-close ms-auto",
                                aria_label: "Close",
                                onclick: move |_| open_signal.set(false),
                            }
                        }
                        div { class: "card-body px-4 pb-4", {children} }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ConfirmDialog(
    title: String,
    message: String,
    open: Signal<bool>,
    onconfirm: EventHandler<()>,
    #[props(default = "Confirm".to_string())] confirm_label: String,
    #[props(default = true)] danger: bool,
    #[props(default = false)] busy: bool,
) -> Element {
    let mut open_signal = open;
    rsx! {
        Modal { title, open,
            p { class: "text-muted", "{message}" }
            div { class: "d-flex justify-content-end gap-2 mt-4",
                Button {
                    variant: "secondary",
                    onclick: move |_| open_signal.set(false),
                    "Cancel"
                }
                Button {
                    variant: if danger { "danger" } else { "primary" },
                    loading: busy,
                    onclick: move |_| onconfirm.call(()),
                    "{confirm_label}"
                }
            }
        }
    }
}
