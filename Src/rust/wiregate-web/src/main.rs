// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Browser entrypoint for the WireGate dashboard.

use wiregate_ui::App;

fn main() {
    console_error_panic_hook::set_once();
    dioxus::launch(App);
}
