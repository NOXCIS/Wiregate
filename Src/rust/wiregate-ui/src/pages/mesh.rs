// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Mesh network topology editor: choose configurations, wire connections and
//! apply the result to the underlying WireGuard interfaces.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_types::ConfigurationDto;

use crate::api;
use crate::auth::use_api;
use crate::components::{ConfirmDialog, Modal, ProtocolBadge};
use crate::i18n::use_i18n;
use crate::toast::use_toasts;

fn node_list(mesh: &Value) -> Vec<(String, String)> {
    mesh.get("nodes")
        .and_then(Value::as_object)
        .map(|nodes| {
            nodes
                .iter()
                .map(|(id, node)| {
                    (
                        id.clone(),
                        node.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .to_string(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn node_position(nodes: &[(String, String)], id: &str) -> (f64, f64) {
    let index = nodes
        .iter()
        .position(|(node_id, _)| node_id == id)
        .unwrap_or(0);
    let total = nodes.len().max(1) as f64;
    let angle = (2.0 * PI * index as f64) / total - PI / 2.0;
    let radius = 140.0;
    (400.0 + radius * angle.cos(), 190.0 + radius * angle.sin())
}

fn is_connected(connections: &[Value], left: &str, right: &str) -> bool {
    connections.iter().any(|connection| {
        let a = api::string_at(connection, &["node_a_id"]);
        let b = api::string_at(connection, &["node_b_id"]);
        (a == left && b == right) || (a == right && b == left)
    })
}

fn connection_count(connections: &[Value], node: &str) -> usize {
    connections
        .iter()
        .filter(|connection| {
            api::string_at(connection, &["node_a_id"]) == node
                || api::string_at(connection, &["node_b_id"]) == node
        })
        .count()
}

#[component]
pub fn MeshPage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();

    let loading = use_signal(|| true);
    let meshes = use_signal(Vec::<Value>::new);
    let configurations = use_signal(Vec::<ConfigurationDto>::new);
    let mut active = use_signal(|| Option::<String>::None);
    let mesh = use_signal(|| Option::<Value>::None);
    let mut error = use_signal(|| Option::<String>::None);
    let mut step = use_signal(|| 1_i32);
    let mut create_name = use_signal(String::new);
    let mut selected = use_signal(Vec::<String>::new);
    let creating = use_signal(|| false);
    let mut node_a = use_signal(String::new);
    let mut node_b = use_signal(String::new);
    let mut pending_node = use_signal(|| Option::<String>::None);
    let mut connection_mode = use_signal(|| false);
    let mut generate_psk = use_signal(|| true);
    let connecting = use_signal(|| false);
    let preview = use_signal(|| Option::<Value>::None);
    let previewing = use_signal(|| false);
    let applying = use_signal(|| false);
    let mut apply_mode = use_signal(|| "modify".to_string());
    let mut delete_open = use_signal(|| false);
    let mut upload_open = use_signal(|| false);
    let upload_busy = use_signal(|| false);
    let mut upload_name = use_signal(String::new);
    let upload_error = use_signal(|| Option::<String>::None);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut loading = loading;
            let mut meshes = meshes;
            let mut configurations = configurations;
            let mut active = active;
            let mut mesh = mesh;
            let mut error = error;
            let mut step = step;
            if let Ok(envelope) = api.get(api::CONFIGURATIONS).await {
                if let Ok(value) = api::envelope(envelope) {
                    if let Ok(items) = serde_json::from_value::<Vec<ConfigurationDto>>(value) {
                        configurations.set(items);
                    }
                }
            }
            match api.get("/api/mesh/list").await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => {
                        let items = api::arr(&value);
                        if let Some(first) = items
                            .first()
                            .and_then(|item| item.get("id"))
                            .and_then(Value::as_str)
                        {
                            active.set(Some(first.to_string()));
                            if let Ok(envelope) = api.get(&format!("/api/mesh/{first}")).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    mesh.set(Some(value));
                                    step.set(2);
                                }
                            }
                        }
                        meshes.set(items);
                    }
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loading.set(false);
        }
    });

    let load_mesh = {
        let api = api.clone();
        EventHandler::new(move |id: String| {
            let api = api.clone();
            active.set(Some(id.clone()));
            let mut mesh = mesh;
            let mut node_a = node_a;
            let mut node_b = node_b;
            let mut preview = preview;
            let mut step = step;
            spawn(async move {
                if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                    match api::envelope(envelope) {
                        Ok(value) => {
                            let names = node_list(&value);
                            node_a
                                .set(names.first().map(|node| node.0.clone()).unwrap_or_default());
                            node_b.set(names.get(1).map(|node| node.0.clone()).unwrap_or_default());
                            preview.set(None);
                            step.set(2);
                            mesh.set(Some(value));
                        }
                        Err(message) => toasts.danger(message),
                    }
                }
            });
        })
    };

    let create = {
        let api = api.clone();
        move |_| {
            let names = (selected)();
            if names.len() < 2 {
                error.set(Some(
                    i18n.tr("Please select at least 2 configurations to create a mesh"),
                ));
                return;
            }
            let api = api.clone();
            let body = json!({ "configurations": names, "name": (create_name)() });
            let mut creating = creating;
            let mut meshes = meshes;
            let mut active = active;
            let mut mesh = mesh;
            let mut error = error;
            let mut step = step;
            let mut preview = preview;
            let toasts = toasts;
            creating.set(true);
            spawn(async move {
                match api.post(api::MESH_CREATE, body).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            if let Some(id) = value.get("id").and_then(Value::as_str) {
                                active.set(Some(id.to_string()));
                                mesh.set(Some(value.clone()));
                                step.set(2);
                                preview.set(None);
                            }
                            if let Ok(envelope) = api.get("/api/mesh/list").await {
                                if let Ok(value) = api::envelope(envelope) {
                                    meshes.set(api::arr(&value));
                                }
                            }
                            error.set(None);
                            selected.set(Vec::new());
                            create_name.set(String::new());
                            toasts.success(i18n.tr("Mesh network created"));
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
                creating.set(false);
            });
        }
    };

    let refresh_active = {
        let api = api.clone();
        EventHandler::new(move |_: ()| {
            let Some(id) = (active)() else {
                return;
            };
            let api = api.clone();
            let mut mesh = mesh;
            spawn(async move {
                if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                    if let Ok(value) = api::envelope(envelope) {
                        mesh.set(Some(value));
                    }
                }
            });
        })
    };

    let toggle_connection = {
        let api = api.clone();
        EventHandler::new(move |(left, right): (String, String)| {
            let Some(id) = (active)() else {
                return;
            };
            if left == right {
                return;
            }
            let existing = is_connected(
                &mesh()
                    .as_ref()
                    .map(|value| {
                        api::arr(&value.get("connections").cloned().unwrap_or(Value::Null))
                    })
                    .unwrap_or_default(),
                &left,
                &right,
            );
            let api = api.clone();
            let mut mesh = mesh;
            let mut connecting = connecting;
            let toasts = toasts;
            connecting.set(true);
            spawn(async move {
                let result = if existing {
                    api.delete(
                        &format!("/api/mesh/{id}/connection"),
                        json!({ "node_a_id": left, "node_b_id": right }),
                    )
                    .await
                } else {
                    api.post(
                        &format!("/api/mesh/{id}/connection"),
                        json!({
                            "node_a_id": left,
                            "node_b_id": right,
                            "generate_preshared_key": (generate_psk)(),
                        }),
                    )
                    .await
                };
                match result {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(if existing {
                                i18n.tr("Connection removed")
                            } else {
                                i18n.tr("Connection added")
                            });
                            if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    mesh.set(Some(value));
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                connecting.set(false);
            });
        })
    };

    let node_click = {
        EventHandler::new(move |id: String| {
            if !connection_mode() {
                return;
            }
            if let Some(first) = (pending_node)() {
                if first == id {
                    pending_node.set(None);
                } else {
                    toggle_connection.call((first, id));
                    pending_node.set(None);
                }
            } else {
                pending_node.set(Some(id));
            }
        })
    };

    let add_connection = {
        move |_| {
            if (node_a)() == (node_b)() {
                error.set(Some(i18n.tr("Choose two different nodes")));
                return;
            }
            toggle_connection.call(((node_a)(), (node_b)()));
        }
    };

    let full_mesh = {
        let api = api.clone();
        move |_| {
            let Some(id) = (active)() else {
                return;
            };
            let nodes = mesh().as_ref().map(node_list).unwrap_or_default();
            let mut entries = Vec::new();
            for (index, (left, _)) in nodes.iter().enumerate() {
                for (right, _) in nodes.iter().skip(index + 1) {
                    entries.push(json!({ "node_a_id": left, "node_b_id": right }));
                }
            }
            let api = api.clone();
            let mut mesh = mesh;
            let mut connecting = connecting;
            let toasts = toasts;
            connecting.set(true);
            spawn(async move {
                match api
                    .post(
                        &api::mesh_connections(&id),
                        json!({
                            "connections": entries,
                            "generate_preshared_keys": (generate_psk)(),
                        }),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Full mesh created"));
                            if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    mesh.set(Some(value));
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                connecting.set(false);
            });
        }
    };

    let clear_connections = {
        let api = api.clone();
        move |_| {
            let Some(id) = (active)() else {
                return;
            };
            let api = api.clone();
            let mut mesh = mesh;
            let mut connecting = connecting;
            let toasts = toasts;
            connecting.set(true);
            spawn(async move {
                match api
                    .post(
                        &api::mesh_connections(&id),
                        json!({ "connections": [], "generate_preshared_keys": false }),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(i18n.tr("Connections cleared"));
                            if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    mesh.set(Some(value));
                                }
                            }
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                connecting.set(false);
            });
        }
    };

    let show_preview = {
        let api = api.clone();
        EventHandler::new(move |_: ()| {
            let Some(id) = (active)() else {
                return;
            };
            let api = api.clone();
            let mut preview = preview;
            let mut previewing = previewing;
            let mut step = step;
            previewing.set(true);
            spawn(async move {
                match api.get(&format!("/api/mesh/{id}/preview")).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            preview.set(Some(value));
                            step.set(3);
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                previewing.set(false);
            });
        })
    };

    let apply = {
        let api = api.clone();
        move |_| {
            let Some(id) = (active)() else {
                return;
            };
            let api = api.clone();
            let mut applying = applying;
            let mut mesh = mesh;
            let mut preview = preview;
            let mut step = step;
            let mut create_name = create_name;
            let toasts = toasts;
            applying.set(true);
            spawn(async move {
                match api
                    .post(
                        &api::mesh_apply(&id),
                        json!({ "create_new": (apply_mode)() == "create" }),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(value) => {
                            let modified =
                                api::arr(&value.get("modified").cloned().unwrap_or(Value::Null))
                                    .len();
                            toasts.success(format!("Mesh applied to {modified} configurations"));
                            if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                                if let Ok(value) = api::envelope(envelope) {
                                    mesh.set(Some(value));
                                }
                            }
                            preview.set(None);
                            step.set(2);
                            create_name.set(String::new());
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                applying.set(false);
            });
        }
    };

    let delete_mesh = {
        let api = api.clone();
        move |_| {
            let Some(id) = (active)() else {
                return;
            };
            let api = api.clone();
            let mut meshes = meshes;
            let mut mesh = mesh;
            let mut active = active;
            let mut delete_open = delete_open;
            let mut step = step;
            let mut preview = preview;
            let toasts = toasts;
            spawn(async move {
                match api.delete(&format!("/api/mesh/{id}"), json!({})).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            delete_open.set(false);
                            mesh.set(None);
                            active.set(None);
                            preview.set(None);
                            step.set(1);
                            if let Ok(envelope) = api.get("/api/mesh/list").await {
                                if let Ok(value) = api::envelope(envelope) {
                                    meshes.set(api::arr(&value));
                                }
                            }
                            toasts.success(i18n.tr("Mesh network deleted"));
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        }
    };

    let upload_node = {
        let api = api.clone();
        move |event: FormEvent| {
            let Some(id) = (active)() else {
                return;
            };
            let Some(file) = event.files().into_iter().next() else {
                return;
            };
            let api = api.clone();
            let mut mesh = mesh;
            let mut upload_busy = upload_busy;
            let mut upload_name = upload_name;
            let mut upload_error = upload_error;
            let toasts = toasts;
            let name = file.name();
            upload_name.set(name.clone());
            upload_error.set(None);
            upload_busy.set(true);
            spawn(async move {
                match file.read_bytes().await {
                    Ok(bytes) => match api
                        .upload(
                            &format!("/api/mesh/{id}/upload"),
                            "file",
                            &name,
                            bytes.to_vec(),
                        )
                        .await
                    {
                        Ok(envelope) => match api::envelope(envelope) {
                            Ok(_) => {
                                toasts.success(i18n.tr("External configuration added"));
                                upload_open.set(false);
                                upload_name.set(String::new());
                                if let Ok(envelope) = api.get(&format!("/api/mesh/{id}")).await {
                                    if let Ok(value) = api::envelope(envelope) {
                                        mesh.set(Some(value));
                                    }
                                }
                            }
                            Err(message) => {
                                upload_error.set(Some(message.clone()));
                                toasts.danger(message);
                            }
                        },
                        Err(error) => {
                            let message = error.message();
                            upload_error.set(Some(message.clone()));
                            toasts.danger(message);
                        }
                    },
                    Err(error) => upload_error.set(Some(error.to_string())),
                }
                upload_busy.set(false);
            });
        }
    };

    let nodes = mesh().as_ref().map(node_list).unwrap_or_default();
    let connections = mesh()
        .as_ref()
        .map(|value| api::arr(&value.get("connections").cloned().unwrap_or(Value::Null)))
        .unwrap_or_default();
    let node_options = nodes
        .iter()
        .map(|(id, name)| (id.clone(), name.clone()))
        .collect::<Vec<_>>();
    let has_mesh = mesh().is_some();
    let can_proceed = !(create_name)().trim().is_empty() && (selected)().len() >= 2;
    let current_step = (step)();

    let preview_value = (preview)();
    let preview_nodes = preview_value
        .as_ref()
        .map(|value| api::arr(&value.get("nodes").cloned().unwrap_or(Value::Null)))
        .unwrap_or_default();
    let preview_connections = preview_value
        .as_ref()
        .map(|value| api::arr(&value.get("connections").cloned().unwrap_or(Value::Null)))
        .unwrap_or_default();
    let peer_entries = preview_value
        .as_ref()
        .map(|value| api::arr(&value.get("peer_entries").cloned().unwrap_or(Value::Null)))
        .unwrap_or_default();
    let warnings = preview_value
        .as_ref()
        .map(|value| api::arr(&value.get("warnings").cloned().unwrap_or(Value::Null)))
        .unwrap_or_default();
    let mut grouped_peers = BTreeMap::<String, Vec<Value>>::new();
    for entry in peer_entries.iter() {
        grouped_peers
            .entry(api::string_at(entry, &["config"]))
            .or_default()
            .push(entry.clone());
    }

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container-fluid px-lg-4",
                h3 { class: "mb-3 text-body", {i18n.tr("Mesh Network Builder")} }

                div { class: "card rounded-3 shadow mb-4",
                    div { class: "card-body",
                        div { class: "d-flex justify-content-between align-items-center mesh-steps",
                            div {
                                class: if current_step >= 1 {
                                    if current_step == 1 { "step-item active current" } else { "step-item active" }
                                } else {
                                    "step-item"
                                },
                                role: "button",
                                onclick: move |_| step.set(1),
                                div { class: "step-circle",
                                    if current_step > 1 {
                                        i { class: "bi bi-check-lg" }
                                    } else {
                                        span { "1" }
                                    }
                                }
                                div { class: "step-label", {i18n.tr("Select Configurations")} }
                            }
                            div { class: if current_step > 1 { "step-line active" } else { "step-line" } }
                            div {
                                class: if current_step >= 2 {
                                    if current_step == 2 { "step-item active current" } else { "step-item active" }
                                } else {
                                    "step-item"
                                },
                                role: "button",
                                onclick: move |_| {
                                    if current_step >= 2 || has_mesh {
                                        step.set(2);
                                    }
                                },
                                div { class: "step-circle",
                                    if current_step > 2 {
                                        i { class: "bi bi-check-lg" }
                                    } else {
                                        span { "2" }
                                    }
                                }
                                div { class: "step-label", {i18n.tr("Build Topology")} }
                            }
                            div { class: if current_step > 2 { "step-line active" } else { "step-line" } }
                            div {
                                class: if current_step >= 3 {
                                    if current_step == 3 { "step-item active current" } else { "step-item active" }
                                } else {
                                    "step-item"
                                },
                                role: "button",
                                onclick: move |_| {
                                    if current_step >= 3 {
                                        step.set(3);
                                    } else if can_proceed {
                                        show_preview.call(());
                                    }
                                },
                                div { class: "step-circle", span { "3" } }
                                div { class: "step-label", {i18n.tr("Preview & Apply")} }
                            }
                        }
                    }
                }

                if let Some(message) = (error)() {
                    div { class: "alert alert-danger", "{message}" }
                }

                if *loading.read() {
                    div { class: "text-center py-5",
                        div { class: "spinner-border text-primary", role: "status",
                            span { class: "visually-hidden", "Loading..." }
                        }
                    }
                } else {
                    if current_step == 1 {
                        div { class: "row g-4 fadeIn",
                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header", {i18n.tr("Mesh Network Name")} }
                                    div { class: "card-body",
                                        input {
                                            r#type: "text",
                                            class: "form-control",
                                            placeholder: "Enter mesh network name...",
                                            value: (create_name)(),
                                            oninput: move |event| create_name.set(event.value()),
                                        }
                                    }
                                }
                            }

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header d-flex align-items-center justify-content-between",
                                        div {
                                            {i18n.tr("Select Configurations")}
                                            span { class: "badge bg-primary ms-2",
                                                "{(selected)().len()} selected"
                                            }
                                        }
                                        div { class: "d-flex gap-2",
                                            button {
                                                class: "btn btn-sm btn-outline-primary",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    selected.set(configurations.iter().map(|config| config.name.clone()).collect());
                                                },
                                                i { class: "bi bi-check-all me-1" }
                                                {i18n.tr("Select All")}
                                            }
                                            button {
                                                class: "btn btn-sm btn-outline-secondary",
                                                r#type: "button",
                                                onclick: move |_| selected.set(Vec::new()),
                                                i { class: "bi bi-x-lg me-1" }
                                                {i18n.tr("Clear")}
                                            }
                                        }
                                    }
                                    div { class: "card-body",
                                        if (configurations)().is_empty() {
                                            div { class: "text-center py-4",
                                                i { class: "bi bi-inbox fs-1 text-muted" }
                                                p { class: "mt-2 text-muted mb-0",
                                                    {i18n.tr("No configurations available")}
                                                }
                                            }
                                        } else {
                                            div { class: "config-grid",
                                                for config in (configurations)().iter() {
                                                    {
                                                        let name = config.name.clone();
                                                        let is_selected = (selected)().contains(&name);
                                                        rsx! {
                                                            div {
                                                                key: "{config.name}",
                                                                class: if is_selected { "config-card selected" } else { "config-card" },
                                                                onclick: {
                                                                    let name = name.clone();
                                                                    move |_| {
                                                                        let mut current = (selected)();
                                                                        if current.contains(&name) {
                                                                            current.retain(|entry| entry != &name);
                                                                        } else {
                                                                            current.push(name.clone());
                                                                        }
                                                                        selected.set(current);
                                                                    }
                                                                },
                                                                div { class: "config-card-inner",
                                                                    div { class: "d-flex align-items-start justify-content-between",
                                                                        div { class: "d-flex align-items-center gap-2",
                                                                            div { class: "form-check mb-0",
                                                                                input {
                                                                                    class: "form-check-input",
                                                                                    r#type: "checkbox",
                                                                                    checked: is_selected,
                                                                                    onclick: move |event| event.stop_propagation(),
                                                                                    onchange: {
                                                                                        let name = config.name.clone();
                                                                                        move |_| {
                                                                                            let mut current = (selected)();
                                                                                            if current.contains(&name) {
                                                                                                current.retain(|entry| entry != &name);
                                                                                            } else {
                                                                                                current.push(name.clone());
                                                                                            }
                                                                                            selected.set(current);
                                                                                        }
                                                                                    },
                                                                                }
                                                                            }
                                                                            div {
                                                                                h6 { class: "mb-0 config-name", "{config.name}" }
                                                                                small { class: "text-muted", "{config.address}" }
                                                                            }
                                                                        }
                                                                        ProtocolBadge {
                                                                            protocol: config.protocol.clone(),
                                                                            has_tor: config.has_tor,
                                                                            mini: true,
                                                                        }
                                                                    }
                                                                    div { class: "config-details mt-3",
                                                                        div { class: "detail-item",
                                                                            i { class: "bi bi-diagram-3" }
                                                                            span { "{config.total_peers} peers" }
                                                                        }
                                                                        div { class: "detail-item",
                                                                            i { class: "bi bi-broadcast" }
                                                                            span { "Port {config.listen_port}" }
                                                                        }
                                                                        div { class: "detail-item",
                                                                            span {
                                                                                class: if config.status { "status-dot active" } else { "status-dot" }
                                                                            }
                                                                            span {
                                                                                if config.status { "Active" } else { "Inactive" }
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
                                        if (selected)().len() == 1 {
                                            div { class: "alert alert-info mt-3 mb-0 d-flex align-items-center",
                                                i { class: "bi bi-info-circle me-2" }
                                                {i18n.tr("Select at least 2 configurations to create a mesh network")}
                                            }
                                        }
                                    }
                                }
                            }

                            if !can_proceed {
                                div { class: "col-12",
                                    div { class: "alert alert-warning d-flex align-items-center mb-0",
                                        i { class: "bi bi-exclamation-triangle me-2" }
                                        div {
                                            if (create_name)().trim().is_empty() {
                                                {i18n.tr("Please enter a mesh network name")}
                                            } else {
                                                {i18n.tr("Please select at least 2 configurations to create a mesh")}
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12 d-flex justify-content-end gap-2",
                                button {
                                    class: "btn btn-dark btn-brand rounded-3 px-4 py-2",
                                    r#type: "button",
                                    disabled: !can_proceed || creating(),
                                    onclick: create,
                                    if creating() {
                                        span { class: "spinner-border spinner-border-sm me-2" }
                                    } else {
                                        i { class: "bi bi-arrow-right-circle me-2" }
                                    }
                                    {i18n.tr("Create Mesh & Continue")}
                                }
                            }
                        }
                    } else if current_step == 2 {
                        div { class: "row g-4 fadeIn",
                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header d-flex align-items-center justify-content-between flex-wrap gap-2",
                                        div { class: "d-flex align-items-center gap-2",
                                            {i18n.tr("Mesh Topology")}
                                            span { class: "badge bg-secondary ms-2", "{nodes.len()} nodes" }
                                            span { class: "badge bg-info ms-1", "{connections.len()} connections" }
                                        }
                                        div { class: "d-flex align-items-center gap-2",
                                            if (meshes)().len() > 1 {
                                                select {
                                                    class: "form-select form-select-sm",
                                                    style: "width: auto;",
                                                    value: (active)().unwrap_or_default(),
                                                    onchange: move |event| load_mesh.call(event.value()),
                                                    for item in (meshes)().iter() {
                                                        option {
                                                            key: "{api::string_at(item, &[\"id\"])}",
                                                            value: "{api::string_at(item, &[\"id\"])}",
                                                            "{api::string_at(item, &[\"name\"])}"
                                                        }
                                                    }
                                                }
                                            }
                                            button {
                                                class: "btn btn-sm btn-outline-secondary",
                                                r#type: "button",
                                                onclick: move |_| refresh_active.call(()),
                                                i { class: "bi bi-arrow-clockwise" }
                                            }
                                        }
                                    }
                                    div { class: "card-body p-0",
                                        div { class: "topology-instructions p-3 border-bottom",
                                            div { class: "d-flex align-items-center gap-3 flex-wrap",
                                                div { class: "instruction-item",
                                                    i { class: "bi bi-cursor-fill text-primary" }
                                                    span { {i18n.tr("Hover a node to inspect it")} }
                                                }
                                                div { class: "instruction-item",
                                                    i { class: "bi bi-link-45deg text-success" }
                                                    span { {i18n.tr("Click two nodes to toggle connection")} }
                                                }
                                                div { class: "instruction-item",
                                                    i { class: "bi bi-arrows-move text-info" }
                                                    span { {i18n.tr("Use connection mode for drawing")} }
                                                }
                                            }
                                        }
                                        div { class: "topology-canvas-container",
                                            svg {
                                                class: "topology-canvas",
                                                width: "100%",
                                                height: "400",
                                                view_box: "0 0 800 400",
                                                defs {
                                                    pattern {
                                                        id: "mesh-grid",
                                                        width: "20",
                                                        height: "20",
                                                        pattern_units: "userSpaceOnUse",
                                                        path {
                                                            d: "M 20 0 L 0 0 0 20",
                                                            fill: "none",
                                                            stroke: "var(--bs-border-color)",
                                                            stroke_width: "0.5",
                                                            opacity: "0.3",
                                                        }
                                                    }
                                                }
                                                rect {
                                                    width: "100%",
                                                    height: "100%",
                                                    fill: "url(#mesh-grid)",
                                                }
                                                for connection in connections.iter() {
                                                    {
                                                        let left = node_position(&nodes, &api::string_at(connection, &["node_a_id"]));
                                                        let right = node_position(&nodes, &api::string_at(connection, &["node_b_id"]));
                                                        rsx! {
                                                            line {
                                                                x1: "{left.0}",
                                                                y1: "{left.1}",
                                                                x2: "{right.0}",
                                                                y2: "{right.1}",
                                                                class: "connection-line",
                                                            }
                                                        }
                                                    }
                                                }
                                                for (id, name) in nodes.iter() {
                                                    {
                                                        let (x, y) = node_position(&nodes, id);
                                                        let count = connection_count(&connections, id);
                                                        let selected_node = (pending_node)().as_deref() == Some(id.as_str());
                                                        let node_id = id.clone();
                                                        rsx! {
                                                            g {
                                                                key: "{id}",
                                                                class: if selected_node { "node-group selected" } else { "node-group" },
                                                                transform: "translate({x}, {y})",
                                                                onclick: move |_| node_click.call(node_id.clone()),
                                                                circle { r: "35", class: "node-circle" }
                                                                circle {
                                                                    r: "12",
                                                                    cx: "25",
                                                                    cy: "-25",
                                                                    class: "connection-count-circle",
                                                                }
                                                                text {
                                                                    x: "25",
                                                                    y: "-21",
                                                                    class: "connection-count-text",
                                                                    "{count}"
                                                                }
                                                                text { y: "-5", class: "node-icon", "🖥️" }
                                                                text { y: "50", class: "node-name", "{name}" }
                                                                text { y: "65", class: "node-address", "{id}" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    div { class: "card-footer",
                                        div { class: "d-flex align-items-center gap-2 flex-wrap",
                                            button {
                                                class: if connection_mode() { "btn btn-sm btn-primary" } else { "btn btn-sm btn-outline-primary" },
                                                r#type: "button",
                                                onclick: move |_| {
                                                    connection_mode.set(!connection_mode());
                                                    pending_node.set(None);
                                                },
                                                i { class: "bi bi-link-45deg me-1" }
                                                if connection_mode() {
                                                    "Exit Connection Mode"
                                                } else {
                                                    {i18n.tr("Connection Mode")}
                                                }
                                            }
                                            button {
                                                class: "btn btn-sm btn-outline-success",
                                                r#type: "button",
                                                disabled: connecting() || nodes.len() < 2,
                                                onclick: full_mesh,
                                                i { class: "bi bi-diagram-3 me-1" }
                                                {i18n.tr("Full Mesh")}
                                            }
                                            button {
                                                class: "btn btn-sm btn-outline-danger",
                                                r#type: "button",
                                                disabled: connecting(),
                                                onclick: clear_connections,
                                                i { class: "bi bi-x-circle me-1" }
                                                {i18n.tr("Clear")}
                                            }
                                            button {
                                                class: "btn btn-sm btn-outline-secondary",
                                                r#type: "button",
                                                onclick: move |_| upload_open.set(true),
                                                i { class: "bi bi-upload me-1" }
                                                {i18n.tr("Add External")}
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header d-flex align-items-center justify-content-between",
                                        div {
                                            {i18n.tr("Connections")}
                                            span { class: "badge bg-secondary ms-2", "{connections.len()}" }
                                        }
                                    }
                                    div { class: "card-body",
                                        div { class: "row g-3 align-items-end mb-4",
                                            div { class: "col-12 col-md-4",
                                                label { class: "form-label small text-muted", {i18n.tr("Node A")} }
                                                select {
                                                    class: "form-select",
                                                    value: (node_a)(),
                                                    onchange: move |event| node_a.set(event.value()),
                                                    for (id, name) in node_options.iter() {
                                                        option { key: "{id}", value: "{id}", "{name}" }
                                                    }
                                                }
                                            }
                                            div { class: "col-12 col-md-4",
                                                label { class: "form-label small text-muted", {i18n.tr("Node B")} }
                                                select {
                                                    class: "form-select",
                                                    value: (node_b)(),
                                                    onchange: move |event| node_b.set(event.value()),
                                                    for (id, name) in node_options.iter() {
                                                        option { key: "{id}", value: "{id}", "{name}" }
                                                    }
                                                }
                                            }
                                            div { class: "col-12 col-md-4",
                                                button {
                                                    class: "btn btn-primary w-100",
                                                    r#type: "button",
                                                    disabled: connecting(),
                                                    onclick: add_connection,
                                                    i { class: "bi bi-link me-1" }
                                                    {i18n.tr("Connect")}
                                                }
                                            }
                                        }

                                        if connections.is_empty() {
                                            div { class: "text-center py-4 text-muted",
                                                i { class: "bi bi-signpost fs-1 mb-2 d-block opacity-50" }
                                                p { class: "mb-0", {i18n.tr("No connections")} }
                                                p { class: "small", {i18n.tr("Connect two nodes to start building the mesh.")} }
                                            }
                                        } else {
                                            div { class: "table-responsive",
                                                table { class: "table table-hover align-middle mb-0",
                                                    thead { class: "table-light",
                                                        tr {
                                                            th { {i18n.tr("From")} }
                                                            th { {i18n.tr("To")} }
                                                            th { {i18n.tr("Preshared key")} }
                                                            th { class: "text-end", {i18n.tr("Actions")} }
                                                        }
                                                    }
                                                    tbody {
                                                        for connection in connections.iter() {
                                                            tr {
                                                                td { code { {api::string_at(connection, &["node_a_id"])} } }
                                                                td { code { {api::string_at(connection, &["node_b_id"])} } }
                                                                td {
                                                                    if !api::string_at(connection, &["preshared_key"]).is_empty() {
                                                                        span { class: "badge bg-secondary", "PSK" }
                                                                    } else {
                                                                        span { class: "text-muted small", "—" }
                                                                    }
                                                                }
                                                                td { class: "text-end",
                                                                    button {
                                                                        class: "btn btn-sm btn-outline-danger",
                                                                        r#type: "button",
                                                                        title: i18n.tr("Remove"),
                                                                        onclick: {
                                                                            let a = api::string_at(connection, &["node_a_id"]);
                                                                            let b = api::string_at(connection, &["node_b_id"]);
                                                                            move |_| toggle_connection.call((a.clone(), b.clone()))
                                                                        },
                                                                        i { class: "bi bi-trash" }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        if !nodes.is_empty() {
                                            details { class: "mt-4",
                                                summary { class: "fw-medium",
                                                    i { class: "bi bi-grid-3x3 me-2" }
                                                    {i18n.tr("Connection Matrix")}
                                                }
                                                div { class: "table-responsive mt-2",
                                                    table { class: "table table-sm table-bordered mb-0",
                                                        thead {
                                                            tr {
                                                                th { }
                                                                for (id, name) in nodes.iter() {
                                                                    th { key: "{id}", class: "text-center",
                                                                        "{name.chars().take(6).collect::<String>()}"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                        tbody {
                                                            for (left_id, left_name) in nodes.iter() {
                                                                tr {
                                                                    th { "{left_name.chars().take(6).collect::<String>()}" }
                                                                    for (right_id, _) in nodes.iter() {
                                                                        {
                                                                            let connected = is_connected(&connections, left_id, right_id);
                                                                            let disabled = left_id == right_id;
                                                                            rsx! {
                                                                                td {
                                                                                    class: if disabled { "matrix-cell disabled" } else if connected { "matrix-cell connected" } else { "matrix-cell" },
                                                                                    onclick: {
                                                                                        let left = left_id.clone();
                                                                                        let right = right_id.clone();
                                                                                        move |_| {
                                                                                            if left != right {
                                                                                                toggle_connection.call((left.clone(), right.clone()));
                                                                                            }
                                                                                        }
                                                                                    },
                                                                                    if disabled {
                                                                                        i { class: "bi bi-dash text-muted" }
                                                                                    } else if connected {
                                                                                        i { class: "bi bi-check-lg text-success" }
                                                                                    } else {
                                                                                        i { class: "bi bi-x text-muted" }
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
                            }

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header", {i18n.tr("Connection Options")} }
                                    div { class: "card-body",
                                        div { class: "form-check form-switch",
                                            input {
                                                class: "form-check-input",
                                                r#type: "checkbox",
                                                role: "switch",
                                                id: "generatePSK",
                                                checked: generate_psk(),
                                                onchange: move |_| generate_psk.set(!generate_psk()),
                                            }
                                            label { class: "form-check-label", r#for: "generatePSK",
                                                {i18n.tr("Generate preshared keys for each connection")}
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12 d-flex justify-content-between",
                                button {
                                    class: "btn btn-outline-secondary rounded-3 px-4 py-2",
                                    r#type: "button",
                                    onclick: move |_| step.set(1),
                                    i { class: "bi bi-arrow-left me-2" }
                                    {i18n.tr("Back")}
                                }
                                button {
                                    class: "btn btn-dark btn-brand rounded-3 px-4 py-2",
                                    r#type: "button",
                                    disabled: !has_mesh || previewing(),
                                    onclick: move |_| show_preview.call(()),
                                    if previewing() {
                                        span { class: "spinner-border spinner-border-sm me-2" }
                                    } else {
                                        i { class: "bi bi-eye me-2" }
                                    }
                                    {i18n.tr("Preview Changes")}
                                }
                            }
                        }
                    } else {
                        div { class: "row g-4 fadeIn",
                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header",
                                        i { class: "bi bi-clipboard-data me-2" }
                                        {i18n.tr("Mesh Preview Summary")}
                                    }
                                    div { class: "card-body",
                                        div { class: "row g-4",
                                            div { class: "col-sm-4",
                                                div { class: "summary-stat",
                                                    div { class: "stat-icon bg-primary-subtle text-primary",
                                                        i { class: "bi bi-hdd-network" }
                                                    }
                                                    div { class: "stat-content",
                                                        div { class: "stat-value", "{preview_nodes.len()}" }
                                                        div { class: "stat-label", {i18n.tr("Nodes")} }
                                                    }
                                                }
                                            }
                                            div { class: "col-sm-4",
                                                div { class: "summary-stat",
                                                    div { class: "stat-icon bg-success-subtle text-success",
                                                        i { class: "bi bi-link-45deg" }
                                                    }
                                                    div { class: "stat-content",
                                                        div { class: "stat-value", "{preview_connections.len()}" }
                                                        div { class: "stat-label", {i18n.tr("Connections")} }
                                                    }
                                                }
                                            }
                                            div { class: "col-sm-4",
                                                div { class: "summary-stat",
                                                    div { class: "stat-icon bg-info-subtle text-info",
                                                        i { class: "bi bi-person-plus" }
                                                    }
                                                    div { class: "stat-content",
                                                        div { class: "stat-value", "{peer_entries.len()}" }
                                                        div { class: "stat-label", {i18n.tr("Peer Entries")} }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            if !warnings.is_empty() {
                                div { class: "col-12",
                                    div { class: "card rounded-3 shadow border-warning",
                                        div { class: "card-header bg-warning-subtle text-warning-emphasis",
                                            i { class: "bi bi-exclamation-triangle me-2" }
                                            {i18n.tr("Warnings")}
                                            span { class: "badge bg-warning text-dark ms-2", "{warnings.len()}" }
                                        }
                                        div { class: "card-body",
                                            for warning in warnings.iter() {
                                                div { class: "d-flex align-items-start gap-2 py-1",
                                                    i { class: "bi bi-info-circle text-warning mt-1" }
                                                    span {
                                                        {format!("{}: {}", api::string_at(warning, &["type"]), warning.get("details").cloned().unwrap_or(Value::Null))}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header d-flex align-items-center justify-content-between",
                                        div {
                                            i { class: "bi bi-diagram-3 me-2" }
                                            {i18n.tr("Peer Entries to Add")}
                                        }
                                        span { class: "badge bg-secondary",
                                            "{grouped_peers.len()} configurations"
                                        }
                                    }
                                    div { class: "card-body p-0",
                                        if peer_entries.is_empty() {
                                            div { class: "text-center py-5 text-muted",
                                                i { class: "bi bi-inbox fs-1" }
                                                p { class: "mt-2 mb-0",
                                                    {i18n.tr("No peer entries to add. Create some connections first.")}
                                                }
                                            }
                                        } else {
                                            for (config_name, entries) in grouped_peers.iter() {
                                                details { key: "{config_name}", class: "border-bottom", open: true,
                                                    summary { class: "p-3 fw-semibold",
                                                        i { class: "bi bi-file-earmark-code me-2" }
                                                        "{config_name}"
                                                        span { class: "badge bg-primary ms-2",
                                                            "+{entries.len()} peers"
                                                        }
                                                    }
                                                    div { class: "table-responsive",
                                                        table { class: "table table-hover mb-0",
                                                            thead { class: "table-light",
                                                                tr {
                                                                    th { {i18n.tr("Peer Name")} }
                                                                    th { {i18n.tr("Public Key")} }
                                                                    th { {i18n.tr("Allowed IPs")} }
                                                                    th { {i18n.tr("Endpoint")} }
                                                                }
                                                            }
                                                            tbody {
                                                                for entry in entries.iter() {
                                                                    tr {
                                                                        td { code { {api::string_at(entry, &["peer_name"])} } }
                                                                        td {
                                                                            code { class: "text-truncate d-inline-block", style: "max-width: 150px;",
                                                                                {
                                                                                    let key = api::string_at(entry, &["public_key"]);
                                                                                    if key.len() > 20 { format!("{}...", &key[..20]) } else { key }
                                                                                }
                                                                            }
                                                                        }
                                                                        td {
                                                                            span { class: "badge bg-secondary",
                                                                                {api::string_at(entry, &["allowed_ips"])}
                                                                            }
                                                                        }
                                                                        td {
                                                                            if api::string_at(entry, &["endpoint"]).is_empty() {
                                                                                span { class: "text-muted small fst-italic", "(dynamic)" }
                                                                            } else {
                                                                                span { class: "text-muted small",
                                                                                    {api::string_at(entry, &["endpoint"])}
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

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header",
                                        i { class: "bi bi-share me-2" }
                                        {i18n.tr("Connection List")}
                                    }
                                    div { class: "card-body",
                                        if preview_connections.is_empty() {
                                            p { class: "text-center text-muted mb-0",
                                                {i18n.tr("No connections defined")}
                                            }
                                        } else {
                                            for connection in preview_connections.iter() {
                                                div { class: "d-flex align-items-center gap-3 py-2 border-bottom",
                                                    div { class: "d-flex align-items-center gap-2",
                                                        i { class: "bi bi-hdd" }
                                                        span { {api::string_at(connection, &["from"])} }
                                                    }
                                                    i { class: "bi bi-arrow-left-right text-muted" }
                                                    div { class: "d-flex align-items-center gap-2",
                                                        i { class: "bi bi-hdd" }
                                                        span { {api::string_at(connection, &["to"])} }
                                                    }
                                                    span { class: "ms-auto",
                                                        if api::bool_at(connection, &["enabled"]) {
                                                            i { class: "bi bi-check-circle-fill text-success" }
                                                        } else {
                                                            i { class: "bi bi-x-circle text-muted" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12",
                                div { class: "card rounded-3 shadow",
                                    div { class: "card-header", {i18n.tr("Apply Mode")} }
                                    div { class: "card-body",
                                        div { class: "d-flex gap-4 flex-wrap",
                                            div { class: "form-check",
                                                input {
                                                    class: "form-check-input",
                                                    r#type: "radio",
                                                    name: "applyMode",
                                                    id: "modeModify",
                                                    value: "modify",
                                                    checked: apply_mode() == "modify",
                                                    onchange: move |_| apply_mode.set("modify".to_string()),
                                                }
                                                label { class: "form-check-label", r#for: "modeModify",
                                                    strong { {i18n.tr("Modify Existing")} }
                                                    br {}
                                                    small { class: "text-muted",
                                                        {i18n.tr("Add peer entries directly to existing configurations")}
                                                    }
                                                }
                                            }
                                            div { class: "form-check",
                                                input {
                                                    class: "form-check-input",
                                                    r#type: "radio",
                                                    name: "applyMode",
                                                    id: "modeCreate",
                                                    value: "create",
                                                    checked: apply_mode() == "create",
                                                    onchange: move |_| apply_mode.set("create".to_string()),
                                                }
                                                label { class: "form-check-label", r#for: "modeCreate",
                                                    strong { {i18n.tr("Create New")} }
                                                    br {}
                                                    small { class: "text-muted",
                                                        {i18n.tr("Create new configurations with mesh settings")}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "col-12 d-flex justify-content-between",
                                button {
                                    class: "btn btn-outline-secondary rounded-3 px-4 py-2",
                                    r#type: "button",
                                    onclick: move |_| step.set(2),
                                    i { class: "bi bi-arrow-left me-2" }
                                    {i18n.tr("Back")}
                                }
                                div { class: "d-flex gap-2",
                                    button {
                                        class: "btn btn-outline-danger rounded-3 px-4 py-2",
                                        r#type: "button",
                                        onclick: move |_| delete_open.set(true),
                                        i { class: "bi bi-x-circle me-2" }
                                        {i18n.tr("Cancel")}
                                    }
                                    button {
                                        class: "btn btn-success rounded-3 px-4 py-2",
                                        r#type: "button",
                                        disabled: peer_entries.is_empty() || applying(),
                                        onclick: apply,
                                        if applying() {
                                            span { class: "spinner-border spinner-border-sm me-2" }
                                        } else {
                                            i { class: "bi bi-check-circle me-2" }
                                        }
                                        {i18n.tr("Apply Mesh")}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Modal { title: i18n.tr("Upload External Configuration"), open: upload_open,
            div { class: "upload-zone",
                if (upload_name)().is_empty() {
                    div { class: "upload-prompt",
                        i { class: "bi bi-cloud-arrow-up" }
                        p { class: "mb-2", {i18n.tr("Drag and drop your WireGuard config here")} }
                        p { class: "text-muted small mb-3",
                            {i18n.tr("Supports .conf files (WireGuard and AmneziaWG)")}
                        }
                        label { class: "btn btn-primary",
                            i { class: "bi bi-folder2-open me-2" }
                            {i18n.tr("Browse Files")}
                            input {
                                r#type: "file",
                                class: "d-none",
                                accept: ".conf",
                                disabled: upload_busy(),
                                onchange: upload_node,
                            }
                        }
                    }
                } else {
                    div { class: "d-flex align-items-center gap-3",
                        div { class: "file-icon", i { class: "bi bi-file-earmark-code" } }
                        div { class: "flex-grow-1",
                            h6 { class: "mb-0", "{(upload_name)()}" }
                            small { class: "text-muted", {i18n.tr("Uploading…")} }
                        }
                        button {
                            class: "btn btn-outline-danger btn-sm",
                            r#type: "button",
                            onclick: move |_| upload_name.set(String::new()),
                            i { class: "bi bi-x-lg" }
                        }
                    }
                }
            }
            if let Some(message) = (upload_error)() {
                div { class: "alert alert-danger mt-3 d-flex align-items-center",
                    i { class: "bi bi-exclamation-triangle-fill me-2" }
                    "{message}"
                }
            }
            div { class: "d-flex justify-content-end gap-2 mt-3",
                button {
                    class: "btn btn-outline-secondary",
                    r#type: "button",
                    onclick: move |_| upload_open.set(false),
                    {i18n.tr("Cancel")}
                }
            }
        }

        ConfirmDialog {
            title: i18n.tr("Delete mesh network"),
            message: i18n.tr("This removes the mesh definition. Peers already written to configurations are kept."),
            open: delete_open,
            onconfirm: move |_| delete_mesh(()),
            confirm_label: i18n.tr("Delete"),
        }
    }
}
