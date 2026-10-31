// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

pub mod backups;
pub mod config_list;
pub mod errors;
pub mod mesh;
pub mod peers;
pub mod public;
pub mod settings;
pub mod signin;
pub mod system_status;
pub mod tools;
pub mod tor;
pub mod tunnel;
pub mod welcome;

use dioxus::prelude::*;

use crate::components::Spinner;

pub fn loading_screen() -> Element {
    rsx! {
        div { class: "page-loading",
            Spinner { label: "Loading…".to_string() }
        }
    }
}
