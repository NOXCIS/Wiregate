// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Small dependency-free SVG line chart used in place of Chart.js panels.

use dioxus::prelude::*;

#[derive(Clone, PartialEq, Debug)]
pub struct LineSeries {
    pub label: String,
    pub color: String,
    pub values: Vec<f64>,
}

impl LineSeries {
    pub fn new(label: impl Into<String>, color: impl Into<String>, values: Vec<f64>) -> Self {
        Self {
            label: label.into(),
            color: color.into(),
            values,
        }
    }
}

#[component]
pub fn SvgLineChart(
    series: Vec<LineSeries>,
    #[props(default = 190)] height: u32,
    #[props(default = false)] legend: bool,
    #[props(default = "Mb/s".to_string())] unit: String,
) -> Element {
    let width = 600.0_f64;
    let height_f = height as f64;
    let inner_top = 12.0;
    let inner_bottom = 12.0;
    let inner_left = 6.0;
    let inner_right = 6.0;
    let chart_height = (height_f - inner_top - inner_bottom).max(1.0);
    let chart_width = (width - inner_left - inner_right).max(1.0);

    let max = series
        .iter()
        .flat_map(|item| item.values.iter().copied())
        .filter(|value| value.is_finite())
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let point_count = series
        .iter()
        .map(|item| item.values.len())
        .max()
        .unwrap_or(0);

    rsx! {
        div { class: "d-flex flex-column h-100 w-100",
            if legend && !series.is_empty() {
                div { class: "d-flex flex-wrap gap-3 align-items-center mb-1",
                    for item in series.iter() {
                        span { key: "{item.label}", class: "d-inline-flex align-items-center gap-1 small text-muted",
                            span {
                                class: "d-inline-block rounded-circle",
                                style: "width: 8px; height: 8px; background-color: {item.color};",
                            }
                            "{item.label}"
                        }
                    }
                }
            }
            if point_count < 2 {
                div { class: "d-flex align-items-center justify-content-center flex-grow-1 text-muted small",
                    "Collecting live samples…"
                }
            } else {
                svg {
                    class: "w-100 flex-grow-1",
                    view_box: "0 0 {width} {height_f}",
                    preserve_aspect_ratio: "none",
                    for step in 0..5 {
                        line {
                            x1: "0",
                            y1: "{inner_top + chart_height * step as f64 / 4.0}",
                            x2: "{width}",
                            y2: "{inner_top + chart_height * step as f64 / 4.0}",
                            stroke: "currentColor",
                            stroke_opacity: "0.12",
                            stroke_width: "1",
                        }
                    }
                    for item in series.iter() {
                        polyline {
                            key: "{item.label}",
                            fill: "none",
                            stroke: "{item.color}",
                            stroke_width: "2",
                            stroke_linecap: "round",
                            stroke_linejoin: "round",
                            points: {
                                let count = item.values.len().max(1);
                                item.values
                                    .iter()
                                    .enumerate()
                                    .map(|(index, value)| {
                                        let x = if count > 1 {
                                            inner_left + chart_width * index as f64 / (count - 1) as f64
                                        } else {
                                            inner_left
                                        };
                                        let ratio = (value / max).clamp(0.0, 1.0);
                                        let y = inner_top + chart_height * (1.0 - ratio);
                                        format!("{x:.2},{y:.2}")
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            }
                        }
                    }
                }
                div { class: "d-flex justify-content-between small text-muted",
                    span { "0 {unit}" }
                    span { "{max:.2} {unit}" }
                }
            }
        }
    }
}
