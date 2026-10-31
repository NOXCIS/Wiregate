// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ToastKind {
    Success,
    Danger,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: String,
    pub message: String,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Toasts {
    pub items: Signal<Vec<Toast>>,
    next_id: Signal<u64>,
}

impl Default for Toasts {
    fn default() -> Self {
        Self::new()
    }
}

impl Toasts {
    pub fn new() -> Self {
        Self {
            items: Signal::new(Vec::new()),
            next_id: Signal::new(1),
        }
    }

    pub fn push(&self, kind: ToastKind, title: impl Into<String>, message: impl Into<String>) {
        let mut next_id = self.next_id;
        let id = next_id();
        next_id.set(id + 1);
        let mut items_signal = self.items;
        items_signal.write().push(Toast {
            id,
            kind,
            title: title.into(),
            message: message.into(),
        });
        let mut items = self.items;
        spawn(async move {
            crate::platform::sleep_ms(6000).await;
            items.write().retain(|toast| toast.id != id);
        });
    }

    pub fn success(&self, message: impl Into<String>) {
        self.push(ToastKind::Success, "Success", message);
    }

    pub fn danger(&self, message: impl Into<String>) {
        self.push(ToastKind::Danger, "Something went wrong", message);
    }

    pub fn warning(&self, message: impl Into<String>) {
        self.push(ToastKind::Warning, "Heads up", message);
    }

    pub fn info(&self, message: impl Into<String>) {
        self.push(ToastKind::Info, "Notice", message);
    }

    pub fn dismiss(&self, id: u64) {
        let mut items_signal = self.items;
        items_signal.write().retain(|toast| toast.id != id);
    }
}

pub fn use_toasts() -> Toasts {
    use_context::<Toasts>()
}
