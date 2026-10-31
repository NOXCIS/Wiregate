// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Ping and traceroute diagnostics for WireGate peers.

use dioxus::prelude::*;
use serde_json::Value;

use crate::api;
use crate::auth::use_api;
use crate::i18n::use_i18n;
use crate::toast::use_toasts;

fn configuration_names(peers: &Value) -> Vec<String> {
    peers
        .as_object()
        .map(|configurations| configurations.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default()
}

fn peer_names(peers: &Value, configuration: &str) -> Vec<String> {
    peers
        .get(configuration)
        .and_then(Value::as_object)
        .map(|items| items.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default()
}

fn peer_ips(peers: &Value, configuration: &str, peer: &str) -> Vec<String> {
    peers
        .get(configuration)
        .and_then(|value| value.get(peer))
        .and_then(|value| value.get("allowed_ips"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

#[component]
pub fn PingPage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let peers = use_signal(|| Value::Null);
    let mut configuration = use_signal(String::new);
    let mut peer = use_signal(String::new);
    let mut target = use_signal(String::new);
    let mut count = use_signal(|| 4_i64);
    let busy = use_signal(|| false);
    let result = use_signal(|| Option::<Value>::None);
    let mut error = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut peers = peers;
            if let Ok(envelope) = api.get(api::PING_PEERS).await {
                if let Ok(value) = api::envelope(envelope) {
                    peers.set(value);
                }
            }
        }
    });

    let configurations = configuration_names(&(peers)());
    let peer_options = peer_names(&(peers)(), &(configuration)());
    let ip_options = peer_ips(&(peers)(), &(configuration)(), &(peer)());

    let run = {
        let api = api.clone();
        move |_| {
            let address = (target)().trim().to_string();
            if address.is_empty() {
                error.set(Some(i18n.tr("Enter a destination IP address")));
                return;
            }
            let api = api.clone();
            let count_value = (count)().to_string();
            let mut busy = busy;
            let mut result = result;
            let mut error = error;
            let toasts = toasts;
            busy.set(true);
            result.set(None);
            spawn(async move {
                match api
                    .get_query(
                        api::PING_EXECUTE,
                        &[
                            ("ipAddress", address.as_str()),
                            ("count", count_value.as_str()),
                        ],
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            result.set(Some(value));
                            error.set(None);
                        }
                        Err(message) => {
                            error.set(Some(message.clone()));
                            toasts.danger(message);
                        }
                    },
                    Err(api_error) => {
                        let message = api_error.message();
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                }
                busy.set(false);
            });
        }
    };

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container",
                h3 { class: "mb-3 text-body", {i18n.tr("Ping")} }
                div { class: "row",
                    div { class: "col-sm-4 d-flex gap-2 flex-column",
                        div {
                            label { class: "mb-1 text-muted", r#for: "configuration_select",
                                small { {i18n.tr("Configuration")} }
                            }
                            select {
                                class: "form-select",
                                id: "configuration_select",
                                disabled: busy(),
                                value: (configuration)(),
                                onchange: move |event| {
                                    configuration.set(event.value());
                                    peer.set(String::new());
                                    target.set(String::new());
                                },
                                option { value: "", disabled: true, selected: (configuration)().is_empty() }
                                for name in configurations.iter() {
                                    option { key: "{name}", value: "{name}", "{name}" }
                                }
                            }
                        }
                        div {
                            label { class: "mb-1 text-muted", r#for: "peer",
                                small { {i18n.tr("Peer")} }
                            }
                            select {
                                class: "form-select",
                                id: "peer",
                                disabled: (configuration)().is_empty() || busy(),
                                value: (peer)(),
                                onchange: move |event| {
                                    peer.set(event.value());
                                    target.set(String::new());
                                },
                                option { value: "", disabled: true, selected: (peer)().is_empty() }
                                for name in peer_options.iter() {
                                    option { key: "{name}", value: "{name}", "{name}" }
                                }
                            }
                        }
                        div {
                            label { class: "mb-1 text-muted", r#for: "ip",
                                small { {i18n.tr("IP Address")} }
                            }
                            select {
                                class: "form-select",
                                id: "ip",
                                disabled: (peer)().is_empty() || busy(),
                                value: (target)(),
                                onchange: move |event| target.set(event.value()),
                                option { value: "", disabled: true, selected: (target)().is_empty() }
                                for ip in ip_options.iter() {
                                    option { key: "{ip}", value: "{ip}", "{ip}" }
                                }
                            }
                        }
                        div { class: "d-flex align-items-center gap-2",
                            div { class: "flex-grow-1 border-top" }
                            small { class: "text-muted", {i18n.tr("OR")} }
                            div { class: "flex-grow-1 border-top" }
                        }
                        div {
                            label { class: "mb-1 text-muted", r#for: "ipAddress",
                                small { {i18n.tr("Enter IP Address / Hostname")} }
                            }
                            input {
                                class: "form-control",
                                r#type: "text",
                                id: "ipAddress",
                                disabled: busy(),
                                value: (target)(),
                                oninput: move |event| target.set(event.value()),
                            }
                        }
                        div { class: "w-100 border-top my-2" }
                        div {
                            label { class: "mb-1 text-muted", r#for: "count_input",
                                small { {i18n.tr("Count")} }
                            }
                            div { class: "d-flex gap-3 align-items-center",
                                button {
                                    class: "btn btn-sm bg-secondary-subtle text-secondary-emphasis",
                                    r#type: "button",
                                    disabled: count() <= 1,
                                    onclick: move |_| count.set((count() - 1).max(1)),
                                    i { class: "bi bi-dash-lg" }
                                }
                                input {
                                    r#type: "number",
                                    id: "count_input",
                                    class: "form-control form-control-sm text-center",
                                    style: "width: 70px",
                                    disabled: busy(),
                                    value: "{count()}",
                                    oninput: move |event| {
                                        count.set(event.value().parse::<i64>().unwrap_or(4).clamp(1, 20));
                                    },
                                }
                                button {
                                    class: "btn btn-sm bg-secondary-subtle text-secondary-emphasis",
                                    r#type: "button",
                                    onclick: move |_| count.set((count() + 1).min(20)),
                                    i { class: "bi bi-plus-lg" }
                                }
                            }
                        }
                        button {
                            class: "btn btn-primary rounded-3 mt-3 position-relative",
                            r#type: "button",
                            disabled: (target)().is_empty() || busy(),
                            onclick: run,
                            if busy() {
                                span { class: "d-block",
                                    span { class: "spinner-border spinner-border-sm", aria_hidden: "true" }
                                    span { class: "visually-hidden", role: "status", "Loading..." }
                                }
                            } else {
                                span { class: "d-block",
                                    i { class: "bi bi-person-walking me-2" }
                                    "Ping!"
                                }
                            }
                        }
                    }

                    div { class: "col-sm-8 position-relative",
                        if let Some(message) = (error)() {
                            div { class: "alert alert-danger", "{message}" }
                        }
                        if let Some(value) = (result)() {
                            div { class: "d-flex flex-column gap-2 w-100",
                                div { class: "card rounded-3 bg-transparent shadow-sm animate__animated animate__fadeIn",
                                    div { class: "card-body row",
                                        div { class: "col-sm",
                                            p { class: "mb-0 text-muted",
                                                small { {i18n.tr("IP Address")} }
                                            }
                                            {api::string_at(&value, &["address"])}
                                        }
                                        if api::string_at(&value, &["geo", "status"]) == "success" {
                                            div { class: "col-sm",
                                                p { class: "mb-0 text-muted",
                                                    small { {i18n.tr("Geolocation")} }
                                                }
                                                {
                                                    let city = api::string_at(&value, &["geo", "city"]);
                                                    let country = api::string_at(&value, &["geo", "country"]);
                                                    if city.is_empty() { country } else { format!("{city}, {country}") }
                                                }
                                            }
                                        }
                                    }
                                }
                                div { class: "card rounded-3 bg-transparent shadow-sm animate__animated animate__fadeIn",
                                    div { class: "card-body",
                                        p { class: "mb-0 text-muted", small { "Is Alive" } }
                                        span {
                                            class: if api::bool_at(&value, &["is_alive"]) { "text-success" } else { "text-danger" },
                                            i {
                                                class: if api::bool_at(&value, &["is_alive"]) { "bi bi-check-circle-fill me-1" } else { "bi bi-x-circle-fill me-1" }
                                            }
                                            if api::bool_at(&value, &["is_alive"]) { "Yes" } else { "No" }
                                        }
                                    }
                                }
                                div { class: "card rounded-3 bg-transparent shadow-sm animate__animated animate__fadeIn",
                                    div { class: "card-body",
                                        p { class: "mb-0 text-muted",
                                            small { {i18n.tr("Average / Min / Max Round Trip Time")} }
                                        }
                                        samp {
                                            "{api::f64_at(&value, &[\"avg_rtt\"])}ms / {api::f64_at(&value, &[\"min_rtt\"])}ms / {api::f64_at(&value, &[\"max_rtt\"])}ms"
                                        }
                                    }
                                }
                                div { class: "card rounded-3 bg-transparent shadow-sm animate__animated animate__fadeIn",
                                    div { class: "card-body",
                                        p { class: "mb-0 text-muted",
                                            small { {i18n.tr("Sent / Received / Lost Package")} }
                                        }
                                        samp {
                                            "{api::f64_at(&value, &[\"package_sent\"]) as i64} / {api::f64_at(&value, &[\"package_received\"]) as i64} / {api::f64_at(&value, &[\"package_loss\"])}"
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "pingPlaceholder bg-body-secondary rounded-3 mb-3", style: "height: 300px" }
                            for index in 0..4 {
                                div {
                                    key: "{index}",
                                    class: if busy() {
                                        "pingPlaceholder bg-body-secondary rounded-3 mb-3 animate__animated animate__flash animate__slower animate__infinite"
                                    } else {
                                        "pingPlaceholder bg-body-secondary rounded-3 mb-3"
                                    },
                                    style: "animation-delay: {index as f64 * 0.15}s;",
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
pub fn TraceroutePage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let mut target = use_signal(String::new);
    let busy = use_signal(|| false);
    let hops = use_signal(Vec::<Value>::new);
    let mut error = use_signal(|| Option::<String>::None);
    let has_run = use_signal(|| false);

    let run = {
        let api = api.clone();
        move |_| {
            let address = (target)().trim().to_string();
            if address.is_empty() {
                error.set(Some(i18n.tr("Enter a destination IP address")));
                return;
            }
            let api = api.clone();
            let mut busy = busy;
            let mut hops = hops;
            let mut error = error;
            let mut has_run = has_run;
            let toasts = toasts;
            busy.set(true);
            has_run.set(false);
            spawn(async move {
                match api
                    .get_query(api::TRACEROUTE_EXECUTE, &[("ipAddress", address.as_str())])
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            hops.set(api::arr(&value));
                            has_run.set(true);
                            error.set(None);
                        }
                        Err(message) => {
                            error.set(Some(message.clone()));
                            toasts.danger(message);
                        }
                    },
                    Err(api_error) => {
                        let message = api_error.message();
                        error.set(Some(message.clone()));
                        toasts.danger(message);
                    }
                }
                busy.set(false);
            });
        }
    };

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-md",
                h3 { class: "mb-3 text-body", {i18n.tr("Traceroute")} }
                div { class: "d-flex gap-2 flex-column mb-5",
                    if let Some(message) = (error)() {
                        div { class: "alert alert-danger", "{message}" }
                    }
                    div {
                        label { class: "mb-1 text-muted", r#for: "ipAddress",
                            small { {i18n.tr("Enter IP Address / Hostname")} }
                        }
                        input {
                            id: "ipAddress",
                            class: "form-control",
                            r#type: "text",
                            disabled: busy(),
                            value: (target)(),
                            oninput: move |event| target.set(event.value()),
                        }
                    }
                    button {
                        class: "btn btn-primary rounded-3 mt-3 position-relative",
                        r#type: "button",
                        disabled: busy() || (target)().is_empty(),
                        onclick: run,
                        if busy() {
                            span { class: "d-block",
                                span { class: "spinner-border spinner-border-sm", aria_hidden: "true" }
                                span { class: "visually-hidden", role: "status", "Loading..." }
                            }
                        } else {
                            span { class: "d-block",
                                i { class: "bi bi-person-walking me-2" }
                                "Trace!"
                            }
                        }
                    }
                }
                div { class: "position-relative",
                    if !has_run() {
                        div { class: "pingPlaceholder bg-body-secondary rounded-3 mb-3", style: "height: 300px" }
                        for index in 0..5 {
                            div {
                                key: "{index}",
                                class: if busy() {
                                    "pingPlaceholder bg-body-secondary rounded-3 mb-3 animate__animated animate__flash animate__slower animate__infinite"
                                } else {
                                    "pingPlaceholder bg-body-secondary rounded-3 mb-3"
                                },
                                style: "animation-delay: {index as f64 * 0.05}s;",
                            }
                        }
                    } else if (hops)().is_empty() {
                        div { class: "text-center py-5 text-muted",
                            i { class: "bi bi-signpost fs-1 mb-3 d-block opacity-50" }
                            p { class: "mb-0", {i18n.tr("The destination did not answer.")} }
                        }
                    } else {
                        div { class: "w-100 mt-2",
                            table { class: "table table-sm rounded-3 w-100",
                                thead {
                                    tr {
                                        th { scope: "col", {i18n.tr("Hop")} }
                                        th { scope: "col", {i18n.tr("IP Address")} }
                                        th { scope: "col", {i18n.tr("Average RTT (ms)")} }
                                        th { scope: "col", {i18n.tr("Min RTT (ms)")} }
                                        th { scope: "col", {i18n.tr("Max RTT (ms)")} }
                                        th { scope: "col", {i18n.tr("Geolocation")} }
                                    }
                                }
                                tbody {
                                    for hop in (hops)().iter() {
                                        tr {
                                            td { small { {format!("{}", api::f64_at(hop, &["hop"]) as i64)} } }
                                            td { small { {api::string_at(hop, &["ip"])} } }
                                            td { small { {api::string_at(hop, &["avg_rtt"])} } }
                                            td { small { {api::string_at(hop, &["min_rtt"])} } }
                                            td { small { {api::string_at(hop, &["max_rtt"])} } }
                                            td {
                                                {
                                                    let city = api::string_at(hop, &["geo", "city"]);
                                                    let country = api::string_at(hop, &["geo", "country"]);
                                                    if !city.is_empty() && !country.is_empty() {
                                                        rsx! { small { "{city}, {country}" } }
                                                    } else {
                                                        rsx! {}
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
}
