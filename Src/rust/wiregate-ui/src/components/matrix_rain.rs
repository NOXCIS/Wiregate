// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Matrix-rain canvas used by the brand cards, sign-in page and error pages.
//!
//! The original Vue project created this canvas imperatively. The Dioxus port
//! keeps the same 12px Consolas grid and 120ms cadence, but owns the animation
//! in Rust so it works without loading any third-party script.

use dioxus::prelude::*;

#[component]
pub fn MatrixRain(id: String, #[props(default = 0.3)] opacity: f64) -> Element {
    #[cfg(target_arch = "wasm32")]
    {
        let canvas_id = id.clone();
        use_effect(move || start_matrix(&canvas_id));
    }
    let _ = opacity;
    rsx! {
        canvas {
            id: "{id}",
            class: "matrix-canvas",
            style: "opacity: {opacity};",
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gloo_timers::callback::Interval;
    use wasm_bindgen::JsCast;
    use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

    struct Column {
        y: i32,
        length: i32,
        speed: i32,
        tick: i32,
        color: u8,
    }

    struct Rain {
        columns: Vec<Column>,
        width: u32,
        height: u32,
    }

    pub fn start_matrix(canvas_id: &str) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let Some(canvas) = document
            .get_element_by_id(canvas_id)
            .and_then(|element| element.dyn_into::<HtmlCanvasElement>().ok())
        else {
            return;
        };
        let Ok(Some(context)) = canvas.get_context("2d") else {
            return;
        };
        let Some(context) = context.dyn_into::<CanvasRenderingContext2d>().ok() else {
            return;
        };

        let rain = Rc::new(RefCell::new(Rain {
            columns: Vec::new(),
            width: 0,
            height: 0,
        }));

        let canvas_clone = canvas.clone();
        let context_clone = context.clone();
        let rain_clone = rain.clone();
        // The dashboard is a long-lived single-page app; the interval lives for
        // the lifetime of the mounted screen.
        let _interval = Interval::new(120, move || {
            draw(&canvas_clone, &context_clone, &mut rain_clone.borrow_mut());
        });
        std::mem::forget(_interval);
    }

    fn draw(canvas: &HtmlCanvasElement, context: &CanvasRenderingContext2d, rain: &mut Rain) {
        let dpr = web_sys::window()
            .map(|window| window.device_pixel_ratio())
            .unwrap_or(1.0);
        let css_width = canvas.client_width().max(1) as u32;
        let css_height = canvas.client_height().max(1) as u32;
        if rain.columns.is_empty() || rain.width != css_width || rain.height != css_height {
            rain.width = css_width;
            rain.height = css_height;
            canvas.set_width((css_width as f64 * dpr) as u32);
            canvas.set_height((css_height as f64 * dpr) as u32);
            let _ = context.set_transform(dpr, 0.0, 0.0, dpr, 0.0, 0.0);
            let tile = 14;
            let count = (css_width / tile).max(1) as usize;
            rain.columns = (0..count)
                .map(|_| Column {
                    y: -((js_sys::Math::random() * 30.0) as i32),
                    length: 5 + (js_sys::Math::random() * 28.0) as i32,
                    speed: if js_sys::Math::random() < 0.2 { 2 } else { 1 },
                    tick: 0,
                    color: (js_sys::Math::random() * 100.0) as u8,
                })
                .collect();
        }

        context.set_font("bold 12px Consolas, monospace");
        context.set_text_align("center");
        context.set_text_baseline("middle");
        context.set_fill_style_str("rgba(0, 0, 0, 0.15)");
        context.fill_rect(0.0, 0.0, css_width as f64, css_height as f64);

        let tile = 14;
        let glyphs = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789$+-*/=%\"'#&_(),.;:?!\\|{}<>[]^~";
        for (index, column) in rain.columns.iter_mut().enumerate() {
            column.tick += 1;
            if column.tick % column.speed != 0 {
                continue;
            }
            let glyph = glyphs[(js_sys::Math::random() * glyphs.len() as f64) as usize] as char;
            let x = (index as i32 * tile + tile / 2) as f64;
            let y = (column.y * tile + tile / 2) as f64;
            if y >= 0.0 && y < css_height as f64 {
                if column.color > 97 {
                    context.set_fill_style_str("rgba(179, 31, 255, 0.72)");
                } else if column.color > 92 {
                    context.set_fill_style_str("rgba(255, 123, 0, 0.65)");
                } else if column.tick % 9 == 0 {
                    context.set_fill_style_str("rgba(144, 144, 144, 0.9)");
                } else {
                    context.set_fill_style_str("rgba(128, 128, 128, 0.62)");
                }
                let _ = context.fill_text(&glyph.to_string(), x, y);
            }
            column.y += 1;
            if column.y - column.length > (css_height as i32 / tile) {
                column.y = -((js_sys::Math::random() * 18.0) as i32);
                column.length = 5 + (js_sys::Math::random() * 28.0) as i32;
                column.speed = if js_sys::Math::random() < 0.2 { 2 } else { 1 };
                column.color = (js_sys::Math::random() * 100.0) as u8;
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
use web::start_matrix;
