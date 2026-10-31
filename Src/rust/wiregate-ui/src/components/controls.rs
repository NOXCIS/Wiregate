// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;

fn field_id(label: &str) -> String {
    let mut id = String::from("field-");
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_string()
}

#[component]
pub fn TextField(
    label: String,
    value: Signal<String>,
    #[props(default = "text".to_string())] kind: String,
    #[props(default = "".to_string())] placeholder: String,
    #[props(default = "".to_string())] hint: String,
    #[props(default = "".to_string())] autocomplete: String,
    #[props(default = false)] required: bool,
    #[props(default = false)] disabled: bool,
    #[props(default = false)] monospace: bool,
    #[props(default = "".to_string())] min: String,
    #[props(default = "".to_string())] max: String,
    #[props(default = "".to_string())] step: String,
) -> Element {
    let mut value = value;
    let id = field_id(&label);
    rsx! {
        div { class: "mb-3",
            if !label.is_empty() {
                label { class: "form-label fw-bold small", r#for: "{id}", "{label}" }
            }
            input {
                id: "{id}",
                class: if monospace { "form-control font-monospace" } else { "form-control" },
                r#type: "{kind}",
                value: "{value}",
                placeholder: "{placeholder}",
                autocomplete: "{autocomplete}",
                required,
                disabled,
                min: "{min}",
                max: "{max}",
                step: "{step}",
                oninput: move |event| value.set(event.value()),
            }
            if !hint.is_empty() {
                div { class: "form-text", "{hint}" }
            }
        }
    }
}

#[component]
pub fn PasswordField(
    label: String,
    value: Signal<String>,
    #[props(default = "".to_string())] placeholder: String,
    #[props(default = "".to_string())] autocomplete: String,
    #[props(default = false)] required: bool,
) -> Element {
    let mut value = value;
    let mut visible = use_signal(|| false);
    let id = field_id(&label);
    rsx! {
        div { class: "mb-3",
            label { class: "form-label fw-bold small", r#for: "{id}", "{label}" }
            div { class: "input-group",
                input {
                    id: "{id}",
                    class: "form-control",
                    r#type: if *visible.read() { "text" } else { "password" },
                    value: "{value}",
                    placeholder: "{placeholder}",
                    autocomplete: "{autocomplete}",
                    required,
                    oninput: move |event| value.set(event.value()),
                }
                button {
                    class: "btn btn-outline-secondary",
                    r#type: "button",
                    title: if *visible.read() { "Hide password" } else { "Show password" },
                    aria_label: if *visible.read() { "Hide password" } else { "Show password" },
                    onclick: move |_| visible.set(!visible()),
                    super::Icon { name: if *visible.read() { "eye-off".to_string() } else { "eye".to_string() }, size: 17 }
                }
            }
        }
    }
}

#[component]
pub fn TextArea(
    label: String,
    value: Signal<String>,
    #[props(default = 6)] rows: u32,
    #[props(default = "".to_string())] placeholder: String,
    #[props(default = true)] monospace: bool,
    #[props(default = "".to_string())] hint: String,
) -> Element {
    let mut value = value;
    let id = field_id(&label);
    rsx! {
        div { class: "mb-3",
            if !label.is_empty() {
                label { class: "form-label fw-bold small", r#for: "{id}", "{label}" }
            }
            textarea {
                id: "{id}",
                class: if monospace { "form-control font-monospace" } else { "form-control" },
                rows: "{rows}",
                placeholder: "{placeholder}",
                value: "{value}",
                oninput: move |event| value.set(event.value()),
            }
            if !hint.is_empty() {
                div { class: "form-text", "{hint}" }
            }
        }
    }
}

#[component]
pub fn SelectField(
    label: String,
    value: Signal<String>,
    options: Vec<(String, String)>,
    #[props(default = "".to_string())] hint: String,
    #[props(default = false)] disabled: bool,
) -> Element {
    let mut value = value;
    let id = field_id(&label);
    rsx! {
        div { class: "mb-3",
            if !label.is_empty() {
                label { class: "form-label fw-bold small", r#for: "{id}", "{label}" }
            }
            select {
                id: "{id}",
                class: "form-select",
                value: "{value}",
                disabled,
                onchange: move |event| value.set(event.value()),
                for (option_value, option_label) in options {
                    option {
                        value: "{option_value}",
                        selected: value() == option_value,
                        "{option_label}"
                    }
                }
            }
            if !hint.is_empty() {
                div { class: "form-text", "{hint}" }
            }
        }
    }
}

#[component]
pub fn Toggle(
    label: String,
    checked: Signal<bool>,
    #[props(default = "".to_string())] hint: String,
    #[props(default = false)] disabled: bool,
) -> Element {
    let mut checked = checked;
    let id = field_id(&label);
    rsx! {
        div { class: "form-check form-switch mb-3",
            input {
                id: "{id}",
                class: "form-check-input",
                r#type: "checkbox",
                role: "switch",
                checked: checked(),
                disabled,
                onchange: move |event| checked.set(event.checked()),
            }
            label { class: "form-check-label", r#for: "{id}",
                span { class: "fw-bold small", "{label}" }
                if !hint.is_empty() {
                    small { class: "text-muted d-block mt-1", "{hint}" }
                }
            }
        }
    }
}

#[component]
pub fn Slider(
    label: String,
    value: Signal<i64>,
    min: i64,
    max: i64,
    #[props(default = "".to_string())] suffix: String,
) -> Element {
    let mut value = value;
    let id = field_id(&label);
    rsx! {
        div { class: "mb-3",
            label { class: "form-label d-flex justify-content-between fw-bold small", r#for: "{id}",
                span { "{label}" }
                span { class: "text-muted", "{value()}{suffix}" }
            }
            input {
                id: "{id}",
                class: "form-range",
                r#type: "range",
                min: "{min}",
                max: "{max}",
                value: "{value()}",
                oninput: move |event| {
                    value.set(event.value().parse().unwrap_or(0));
                },
            }
        }
    }
}

#[component]
pub fn Button(
    #[props(default = "button".to_string())] kind: String,
    #[props(default = "secondary".to_string())] variant: String,
    #[props(default = false)] disabled: bool,
    #[props(default = false)] loading: bool,
    #[props(default = "".to_string())] icon: String,
    children: Element,
    #[props(default)] onclick: Option<EventHandler<MouseEvent>>,
) -> Element {
    let class = match variant.as_str() {
        "primary" | "brand" => "btn btn-dark btn-brand rounded-3",
        "danger" => "btn btn-outline-danger rounded-3",
        "success" => "btn btn-outline-success rounded-3",
        "warning" => "btn btn-outline-warning rounded-3",
        "ghost" | "link" => "btn btn-link text-body p-0",
        _ => "btn bg-primary-subtle text-primary-emphasis rounded-3 border border-1 border-primary-subtle",
    };
    rsx! {
        button {
            class: "{class}",
            r#type: "{kind}",
            disabled: disabled || loading,
            onclick: move |event| {
                if let Some(handler) = onclick {
                    handler.call(event);
                }
            },
            if loading {
                span { class: "spinner-border spinner-border-sm me-2", role: "status" }
            } else if !icon.is_empty() {
                super::Icon { name: icon, size: 16, class: "me-2" }
            }
            {children}
        }
    }
}

#[component]
pub fn IconButton(
    icon: String,
    #[props(default = "".to_string())] title: String,
    #[props(default = "ghost".to_string())] variant: String,
    #[props(default = false)] disabled: bool,
    #[props(default)] onclick: Option<EventHandler<MouseEvent>>,
) -> Element {
    let class = match variant.as_str() {
        "danger" => "btn btn-sm btn-outline-danger border-0",
        "primary" => "btn btn-sm btn-outline-primary border-0",
        _ => "btn btn-sm btn-link text-body p-1 border-0",
    };
    rsx! {
        button {
            class: "{class}",
            r#type: "button",
            title: "{title}",
            aria_label: "{title}",
            disabled,
            onclick: move |event| {
                if let Some(handler) = onclick {
                    handler.call(event);
                }
            },
            super::Icon { name: icon, size: 17 }
        }
    }
}
