// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;
use qrcode::types::Color;
use qrcode::QrCode;

/// Render a QR code as a single SVG path so it stays crisp at any size and can
/// be printed or saved from the page.
#[component]
pub fn QrCodeImage(text: String, #[props(default = 240)] size: u32) -> Element {
    let (modules, path) = match QrCode::new(text.as_bytes()) {
        Ok(code) => {
            let width = code.width();
            let colors = code.to_colors();
            let mut path = String::new();
            for (index, color) in colors.iter().enumerate() {
                if *color == Color::Dark {
                    let x = index % width;
                    let y = index / width;
                    path.push_str(&format!("M{x} {y}h1v1h-1z"));
                }
            }
            (width, path)
        }
        Err(_) => (0usize, String::new()),
    };
    if modules == 0 {
        return rsx! {
            div { class: "qr-invalid", "Unable to render QR code" }
        };
    }
    rsx! {
        div {
            class: "qr-frame rounded-3 bg-white p-2 d-inline-block",
            style: "width: {size}px; height: {size}px;",
            svg {
                view_box: "0 0 {modules} {modules}",
                width: "100%",
                height: "100%",
                shape_rendering: "crispEdges",
                path { d: "{path}", fill: "#000" }
            }
        }
    }
}
