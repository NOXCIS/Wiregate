// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Configuration backup and restore: create snapshots, download archives and
//! upload a `.7z` bundle produced by another WireGate instance.

use dioxus::prelude::*;
use serde_json::{json, Value};

use crate::api;
use crate::auth::use_api;
use crate::components::ConfirmDialog;
use crate::i18n::use_i18n;
use crate::toast::use_toasts;
use crate::use_services;

#[derive(Clone, PartialEq)]
struct BackupGroup {
    name: String,
    existing: bool,
    items: Vec<Value>,
}

#[derive(Clone, PartialEq)]
struct SelectedBackup {
    group: String,
    filename: String,
    date: String,
    database: bool,
    hooks: bool,
    existing: bool,
}

fn load_groups(value: &Value) -> Vec<BackupGroup> {
    let mut next = Vec::new();
    for (key, existing) in [
        ("ExistingConfigurations", true),
        ("NonExistingConfigurations", false),
    ] {
        if let Some(map) = value.get(key).and_then(Value::as_object) {
            for (name, items) in map {
                next.push(BackupGroup {
                    name: name.clone(),
                    existing,
                    items: api::arr(items),
                });
            }
        }
    }
    next.sort_by(|left, right| left.name.cmp(&right.name));
    next
}

#[component]
pub fn RestorePage() -> Element {
    let api = use_api();
    let i18n = use_i18n();
    let toasts = use_toasts();
    let services = use_services();

    let mut groups = use_signal(Vec::<BackupGroup>::new);
    let loading = use_signal(|| true);
    let mut error = use_signal(|| Option::<String>::None);
    let busy = use_signal(|| Option::<String>::None);
    let mut expanded = use_signal(Vec::<String>::new);
    let mut selected = use_signal(|| Option::<SelectedBackup>::None);
    let restoring = use_signal(|| false);
    let mut delete_open = use_signal(|| false);
    let mut delete_target = use_signal(|| Option::<(String, String)>::None);
    let upload_name = use_signal(String::new);
    let upload_bytes = use_signal(Vec::<u8>::new);
    let upload_busy = use_signal(|| false);

    let api_load = api.clone();
    use_future(move || {
        let api = api_load.clone();
        async move {
            let mut groups = groups;
            let mut loading = loading;
            let mut error = error;
            match api.get(api::BACKUPS_ALL).await {
                Ok(envelope) => match api::envelope(envelope) {
                    Ok(value) => groups.set(load_groups(&value)),
                    Err(message) => error.set(Some(message)),
                },
                Err(api_error) => error.set(Some(api_error.message())),
            }
            loading.set(false);
        }
    });

    let api_refresh = api.clone();
    let reload = EventHandler::new(move |_: ()| {
        let api = api_refresh.clone();
        spawn(async move {
            if let Ok(envelope) = api.get(api::BACKUPS_ALL).await {
                if let Ok(value) = api::envelope(envelope) {
                    groups.set(load_groups(&value));
                }
            }
        });
    });

    let create = {
        let api = api.clone();
        EventHandler::new(move |name: String| {
            let api = api.clone();
            let mut busy = busy;
            let toasts = toasts;
            busy.set(Some(name.clone()));
            spawn(async move {
                match api
                    .post(
                        &format!(
                            "{}?configurationName={}",
                            api::BACKUP_CREATE,
                            urlencode(&name)
                        ),
                        json!({}),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(format!("Backup created for {name}"));
                            reload.call(());
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                busy.set(None);
            });
        })
    };

    let restore = {
        let api = api.clone();
        move |_| {
            let Some(target) = (selected)() else {
                return;
            };
            let api = api.clone();
            let mut restoring = restoring;
            let mut selected = selected;
            let toasts = toasts;
            restoring.set(true);
            spawn(async move {
                match api
                    .post(
                        api::BACKUP_RESTORE,
                        json!({
                            "configurationName": target.group,
                            "backupFileName": target.filename,
                        }),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(format!(
                                "{} restored from {}",
                                target.group, target.filename
                            ));
                            selected.set(None);
                            reload.call(());
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
                restoring.set(false);
            });
        }
    };

    let download = {
        let api = api.clone();
        let platform = services.platform.clone();
        EventHandler::new(move |(name, file): (String, String)| {
            let api = api.clone();
            let platform = platform.clone();
            let toasts = toasts;
            spawn(async move {
                match api
                    .download(
                        api::BACKUP_DOWNLOAD,
                        &[
                            ("configurationName", name.as_str()),
                            ("backupFileName", file.as_str()),
                        ],
                    )
                    .await
                {
                    Ok(bytes) => {
                        let filename = file.replace(".conf", "_complete.7z");
                        platform.download_bytes(&filename, &bytes, "application/x-7z-compressed");
                        toasts.success(format!("Downloaded {filename}"));
                    }
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        })
    };

    let ask_delete = {
        EventHandler::new(move |(name, file): (String, String)| {
            delete_target.set(Some((name, file)));
            delete_open.set(true);
        })
    };

    let confirm_delete = {
        let api = api.clone();
        move |_| {
            let Some((name, file)) = (delete_target)() else {
                return;
            };
            let api = api.clone();
            let mut delete_open = delete_open;
            let toasts = toasts;
            spawn(async move {
                match api
                    .post(
                        api::BACKUP_DELETE,
                        json!({ "configurationName": name, "backupFileName": file }),
                    )
                    .await
                {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            delete_open.set(false);
                            toasts.success(i18n.tr("Backup deleted"));
                            reload.call(());
                        }
                        Err(message) => toasts.danger(message),
                    },
                    Err(api_error) => toasts.danger(api_error.message()),
                }
            });
        }
    };

    let choose_file = move |event: FormEvent| {
        let Some(file) = event.files().into_iter().next() else {
            return;
        };
        let name = file.name();
        let mut upload_name = upload_name;
        let mut upload_bytes = upload_bytes;
        let mut error = error;
        upload_name.set(name.clone());
        upload_bytes.set(Vec::new());
        spawn(async move {
            match file.read_bytes().await {
                Ok(bytes) => upload_bytes.set(bytes.to_vec()),
                Err(read_error) => error.set(Some(read_error.to_string())),
            }
        });
    };

    let upload = {
        let api = api.clone();
        move |_| {
            let name = (upload_name)();
            let bytes = (upload_bytes)();
            if name.is_empty() || bytes.is_empty() {
                error.set(Some(i18n.tr("Please select a file to upload")));
                return;
            }
            let api = api.clone();
            let mut upload_busy = upload_busy;
            let mut upload_name = upload_name;
            let mut upload_bytes = upload_bytes;
            let mut error = error;
            let toasts = toasts;
            upload_busy.set(true);
            spawn(async move {
                match api.upload(api::BACKUP_UPLOAD, "files", &name, bytes).await {
                    Ok(envelope) => match api::envelope(envelope) {
                        Ok(_) => {
                            toasts.success(format!("Uploaded {name}"));
                            upload_name.set(String::new());
                            upload_bytes.set(Vec::new());
                            reload.call(());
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
                upload_busy.set(false);
            });
        }
    };

    let all_groups = (groups)();
    let existing_groups = all_groups
        .iter()
        .filter(|group| group.existing)
        .cloned()
        .collect::<Vec<_>>();
    let missing_groups = all_groups
        .iter()
        .filter(|group| !group.existing)
        .cloned()
        .collect::<Vec<_>>();
    let has_backups = !all_groups.is_empty();
    let selected_backup = (selected)();

    rsx! {
        div { class: "mt-md-5 mt-3 text-body",
            div { class: "container mb-4",
                h3 { class: "mb-3 text-body", {i18n.tr("Restore Configuration")} }

                div { class: "mb-4",
                    h4 { {i18n.tr("Upload Backup")} }
                    div { class: "card rounded-3",
                        div { class: "card-body",
                            div { class: "upload-zone p-4 rounded-3",
                                div { class: "text-center mb-3",
                                    i { class: "bi bi-cloud-upload fs-1" }
                                    p { class: "mb-0", {i18n.tr("Drag and drop your backup file here")} }
                                    p { class: "text-muted", small { {i18n.tr("or")} } }
                                }
                                div { class: "row align-items-end g-3",
                                    div { class: "col",
                                        label { class: "form-label", {i18n.tr("Select backup file")} }
                                        div { class: "input-group",
                                            input {
                                                r#type: "file",
                                                class: "form-control",
                                                accept: ".7z",
                                                disabled: upload_busy(),
                                                onchange: choose_file,
                                            }
                                            if !(upload_name)().is_empty() {
                                                div {
                                                    class: "input-group-text text-truncate",
                                                    style: "max-width: 200px;",
                                                    title: "{(upload_name)()}",
                                                    "{(upload_name)()}"
                                                }
                                            }
                                        }
                                    }
                                    div { class: "col-auto",
                                        button {
                                            class: "ms-md-auto py-2 text-decoration-none btn text-primary-emphasis bg-primary-subtle rounded-3 border-1 border-primary-subtle",
                                            r#type: "button",
                                            disabled: (upload_name)().is_empty() || upload_busy(),
                                            onclick: upload,
                                            if upload_busy() {
                                                span { class: "spinner-border spinner-border-sm me-2" }
                                            } else {
                                                i { class: "bi bi-cloud-upload me-2" }
                                            }
                                            {i18n.tr("Upload")}
                                        }
                                    }
                                }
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
                    if !has_backups {
                        div { class: "text-center py-5 text-muted",
                            i { class: "bi bi-archive fs-1 mb-3 d-block opacity-50" }
                            p { class: "mb-0", {i18n.tr("No backups yet")} }
                        }
                    }

                    div {
                        class: if selected_backup.is_some() { "restore-steps d-flex mb-5 align-items-center" } else { "restore-steps active d-flex mb-5 align-items-center" },
                        role: "button",
                        onclick: move |_| selected.set(None),
                        div { class: "d-flex text-decoration-none text-body flex-grow-1 align-items-center gap-3",
                            h1 { class: "mb-0", style: "line-height: 0;",
                                i { class: "bi bi-1-circle-fill" }
                            }
                            div {
                                h4 { class: "mb-0", {i18n.tr("Step 1")} }
                                small { class: "text-muted",
                                    if selected_backup.is_some() {
                                        {i18n.tr("Click to change a backup")}
                                    } else {
                                        {i18n.tr("Select a backup you want to restore")}
                                    }
                                }
                            }
                        }
                        if let Some(target) = selected_backup.as_ref() {
                            div { class: "ms-sm-auto d-none d-sm-block",
                                small { class: "text-muted", {i18n.tr("Selected Backup")} }
                                h6 { samp { "{target.filename}" } }
                            }
                        }
                    }

                    if selected_backup.is_none() {
                        if !existing_groups.is_empty() {
                            div { class: "mb-4",
                                h5 { class: "mb-3 d-flex align-items-center gap-2",
                                    i { class: "bi bi-check-circle-fill text-success" }
                                    {i18n.tr("Existing Configurations")}
                                }
                                div { class: "d-flex gap-3 flex-column",
                                    for group in existing_groups.iter() {
                                        BackupGroupCard {
                                            key: "{group.name}",
                                            group: group.clone(),
                                            expanded: (expanded)().contains(&group.name),
                                            busy: (busy)().as_deref() == Some(group.name.as_str()),
                                            on_toggle: {
                                                let name = group.name.clone();
                                                move |_| {
                                                    let mut current = (expanded)();
                                                    if current.contains(&name) {
                                                        current.retain(|entry| entry != &name);
                                                    } else {
                                                        current.push(name.clone());
                                                    }
                                                    expanded.set(current);
                                                }
                                            },
                                            on_create: {
                                                let name = group.name.clone();
                                                move |_| create.call(name.clone())
                                            },
                                            on_download: move |(name, file)| download.call((name, file)),
                                            on_select: move |target| selected.set(Some(target)),
                                            on_delete: move |(name, file)| ask_delete.call((name, file)),
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "mb-4",
                            h5 { class: "mb-3 d-flex align-items-center gap-2",
                                i { class: "bi bi-dash-circle-fill text-secondary" }
                                {i18n.tr("Non-Existing Configurations")}
                            }
                            div { class: "d-flex gap-3 flex-column",
                                if missing_groups.is_empty() {
                                    div { class: "card rounded-3",
                                        div { class: "card-body",
                                            p { class: "mb-0 text-muted",
                                                {i18n.tr("No non-existing configuration backups available")}
                                            }
                                        }
                                    }
                                } else {
                                    for group in missing_groups.iter() {
                                        BackupGroupCard {
                                            key: "{group.name}",
                                            group: group.clone(),
                                            expanded: (expanded)().contains(&group.name),
                                            busy: false,
                                            on_toggle: {
                                                let name = group.name.clone();
                                                move |_| {
                                                    let mut current = (expanded)();
                                                    if current.contains(&name) {
                                                        current.retain(|entry| entry != &name);
                                                    } else {
                                                        current.push(name.clone());
                                                    }
                                                    expanded.set(current);
                                                }
                                            },
                                            on_create: move |_| {},
                                            on_download: move |(name, file)| download.call((name, file)),
                                            on_select: move |target| selected.set(Some(target)),
                                            on_delete: move |(name, file)| ask_delete.call((name, file)),
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div { class: "my-5",
                        div {
                            class: if selected_backup.is_some() { "restore-steps active d-flex text-decoration-none text-body flex-grow-1 align-items-center gap-3" } else { "restore-steps d-flex text-decoration-none text-body flex-grow-1 align-items-center gap-3" },
                            h1 { class: "mb-0", style: "line-height: 0;",
                                i { class: "bi bi-2-circle-fill" }
                            }
                            div {
                                h4 { class: "mb-0", {i18n.tr("Step 2")} }
                                small { class: "text-muted",
                                    if selected_backup.is_some() {
                                        {i18n.tr("Confirm & edit restore information")}
                                    } else {
                                        {i18n.tr("Backup not selected")}
                                    }
                                }
                            }
                        }
                    }

                    if let Some(target) = selected_backup.as_ref() {
                        div { class: "d-flex flex-column gap-5 fadeIn",
                            div { class: "card rounded-3 shadow-sm",
                                div { class: "card-body d-flex flex-wrap gap-3 align-items-center",
                                    div {
                                        small { class: "text-muted d-block", {i18n.tr("Configuration")} }
                                        h5 { class: "mb-0", samp { "{target.group}" } }
                                    }
                                    div {
                                        small { class: "text-muted d-block", {i18n.tr("Backup file")} }
                                        h6 { class: "mb-0", samp { "{target.filename}" } }
                                    }
                                    div {
                                        small { class: "text-muted d-block", {i18n.tr("Created")} }
                                        h6 { class: "mb-0", samp { "{target.date}" } }
                                    }
                                    div { class: "ms-auto d-flex gap-2",
                                        span {
                                            class: if target.database { "badge bg-success" } else { "badge bg-secondary" },
                                            i { class: "bi bi-database me-1" }
                                            if target.database { "Database" } else { "No database" }
                                        }
                                        if target.hooks {
                                            span { class: "badge bg-secondary",
                                                i { class: "bi bi-hdd-stack me-1" }
                                                {i18n.tr("Hooks")}
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "card rounded-3",
                                div { class: "card-header", {i18n.tr("Database File")} }
                                div { class: "card-body",
                                    if target.database {
                                        div { class: "d-flex gap-3 align-items-center text-success",
                                            i { class: "bi bi-check-circle-fill fs-4" }
                                            span { {i18n.tr("This backup includes a database dump with peer history.")} }
                                        }
                                    } else {
                                        div { class: "d-flex gap-3 align-items-center text-muted",
                                            i { class: "bi bi-x-circle-fill fs-4" }
                                            span { {i18n.tr("This backup does not include a database dump.")} }
                                        }
                                    }
                                }
                            }

                            div { class: "d-flex gap-3",
                                button {
                                    class: "btn btn-dark btn-brand rounded-3 px-3 py-2 shadow ms-auto",
                                    r#type: "button",
                                    disabled: restoring(),
                                    onclick: restore,
                                    if restoring() {
                                        span { class: "spinner-border spinner-border-sm me-2" }
                                    } else {
                                        i { class: "bi bi-clock-history me-2" }
                                    }
                                    if restoring() {
                                        {i18n.tr("Restoring...")}
                                    } else {
                                        {i18n.tr("Restore")}
                                    }
                                }
                                button {
                                    class: "btn btn-danger rounded-3 px-3 py-2",
                                    r#type: "button",
                                    disabled: restoring(),
                                    onclick: move |_| selected.set(None),
                                    i { class: "bi bi-x-lg me-2" }
                                    {i18n.tr("Cancel")}
                                }
                            }
                        }
                    }
                }
            }
        }

        ConfirmDialog {
            title: i18n.tr("Delete backup"),
            message: i18n.tr("The archive, database dump and hook scripts for this snapshot are removed."),
            open: delete_open,
            onconfirm: confirm_delete,
            confirm_label: i18n.tr("Delete"),
        }
    }
}

#[component]
fn BackupGroupCard(
    group: BackupGroup,
    expanded: bool,
    busy: bool,
    on_toggle: EventHandler<()>,
    on_create: EventHandler<()>,
    on_download: EventHandler<(String, String)>,
    on_select: EventHandler<SelectedBackup>,
    on_delete: EventHandler<(String, String)>,
) -> Element {
    let i18n = use_i18n();
    rsx! {
        div { class: "card rounded-3 shadow-sm",
            div { class: "card-body d-flex align-items-center gap-3",
                button {
                    class: "d-flex align-items-center gap-3 flex-grow-1 border-0 bg-transparent text-start text-body p-0",
                    r#type: "button",
                    onclick: move |_| on_toggle.call(()),
                    div { class: "d-flex gap-3 align-items-center",
                        h6 { class: "mb-0", samp { "{group.name}" } }
                        small { class: "text-muted",
                            if group.items.len() == 1 {
                                "1 Backup"
                            } else {
                                "{group.items.len()} Backups"
                            }
                        }
                    }
                    h5 {
                        class: if expanded { "ms-auto mb-0 dropdownIcon active" } else { "ms-auto mb-0 dropdownIcon" },
                        i { class: "bi bi-chevron-down" }
                    }
                }
                if group.existing {
                    button {
                        class: "btn btn-sm btn-outline-secondary",
                        r#type: "button",
                        disabled: busy,
                        onclick: move |_| on_create.call(()),
                        if busy {
                            span { class: "spinner-border spinner-border-sm me-1" }
                        } else {
                            i { class: "bi bi-plus-lg me-1" }
                        }
                        {i18n.tr("Create backup")}
                    }
                }
            }
            if expanded {
                div { class: "card-footer p-3 d-flex flex-column gap-2",
                    if group.items.is_empty() {
                        p { class: "mb-0 text-muted small",
                            {i18n.tr("No snapshots in this backup directory.")}
                        }
                    }
                    for item in group.items.iter() {
                        div { key: "{api::string_at(item, &[\"filename\"])}", class: "card rounded-3 shadow-sm",
                            div { class: "card-body d-flex p-3 gap-3 align-items-center",
                                div {
                                    class: "d-flex gap-3 align-items-center flex-grow-1 flex-wrap",
                                    small {
                                        i { class: "bi bi-file-earmark me-2" }
                                        samp { {api::string_at(item, &["filename"])} }
                                    }
                                    small {
                                        i { class: "bi bi-clock-history me-2" }
                                        samp { {api::string_at(item, &["backupDate"])} }
                                    }
                                    small {
                                        i { class: "bi bi-database me-2" }
                                        if api::bool_at(item, &["database"]) { "Yes" } else { "No" }
                                    }
                                    if api::bool_at(item, &["iptables_scripts"]) {
                                        span { class: "badge bg-secondary", {i18n.tr("Hooks")} }
                                    }
                                }
                                div { class: "d-flex gap-2",
                                    button {
                                        class: "btn btn-sm btn-outline-secondary",
                                        r#type: "button",
                                        title: i18n.tr("Download archive"),
                                        onclick: {
                                            let name = group.name.clone();
                                            let file = api::string_at(item, &["filename"]);
                                            move |_| on_download.call((name.clone(), file.clone()))
                                        },
                                        i { class: "bi bi-download" }
                                    }
                                    button {
                                        class: "btn btn-sm btn-outline-primary",
                                        r#type: "button",
                                        title: i18n.tr("Restore"),
                                        onclick: {
                                            let target = SelectedBackup {
                                                group: group.name.clone(),
                                                filename: api::string_at(item, &["filename"]),
                                                date: api::string_at(item, &["backupDate"]),
                                                database: api::bool_at(item, &["database"]),
                                                hooks: api::bool_at(item, &["iptables_scripts"]),
                                                existing: group.existing,
                                            };
                                            move |_| on_select.call(target.clone())
                                        },
                                        i { class: "bi bi-clock-history" }
                                    }
                                    button {
                                        class: "btn btn-sm bg-danger-subtle text-danger-emphasis border-danger-subtle rounded-3",
                                        r#type: "button",
                                        onclick: {
                                            let name = group.name.clone();
                                            let file = api::string_at(item, &["filename"]);
                                            move |_| on_delete.call((name.clone(), file.clone()))
                                        },
                                        i { class: "bi bi-trash-fill" }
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

fn urlencode(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => character.to_string(),
            other => format!("%{:02X}", other as u32),
        })
        .collect()
}
