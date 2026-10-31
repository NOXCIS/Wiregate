// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Platform services behind a trait so components never branch on target.

use std::sync::Arc;

pub trait Platform: Send + Sync + 'static {
    fn set_theme(&self, theme: &str);
    fn store_get(&self, key: &str) -> Option<String>;
    fn store_set(&self, key: &str, value: &str);
    fn download_bytes(&self, filename: &str, bytes: &[u8], mime: &str);
    fn copy_text(&self, text: &str) -> bool;
    fn open_external(&self, url: &str);
    fn notify(&self, title: &str, body: &str);
    fn now_millis(&self) -> f64;
}

pub fn default_platform() -> Arc<dyn Platform> {
    #[cfg(target_arch = "wasm32")]
    {
        Arc::new(web::WebPlatform)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Arc::new(native::NativePlatform::default())
    }
}

pub async fn sleep_ms(millis: u64) {
    #[cfg(target_arch = "wasm32")]
    {
        gloo_timers::future::TimeoutFuture::new(millis as u32).await;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::time::sleep(std::time::Duration::from_millis(millis)).await;
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::Platform;
    use wasm_bindgen::JsCast;

    pub struct WebPlatform;

    impl Platform for WebPlatform {
        fn set_theme(&self, theme: &str) {
            if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                if let Some(root) = document.document_element() {
                    let _ = root.set_attribute("data-theme", theme);
                    let _ = root.set_attribute("data-bs-theme", theme);
                }
            }
        }

        fn store_get(&self, key: &str) -> Option<String> {
            web_sys::window()
                .and_then(|window| window.local_storage().ok().flatten())
                .and_then(|storage| storage.get_item(key).ok().flatten())
        }

        fn store_set(&self, key: &str, value: &str) {
            if let Some(storage) =
                web_sys::window().and_then(|window| window.local_storage().ok().flatten())
            {
                let _ = storage.set_item(key, value);
            }
        }

        fn download_bytes(&self, filename: &str, bytes: &[u8], mime: &str) {
            let Some(document) = web_sys::window().and_then(|window| window.document()) else {
                return;
            };
            let array = js_sys::Uint8Array::from(bytes);
            let parts = js_sys::Array::new();
            parts.push(&array);
            let options = web_sys::BlobPropertyBag::new();
            options.set_type(mime);
            let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
            else {
                return;
            };
            let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
                return;
            };
            let Ok(anchor) = document.create_element("a") else {
                return;
            };
            let _ = anchor.set_attribute("href", &url);
            let _ = anchor.set_attribute("download", filename);
            if let Some(anchor) = anchor.dyn_ref::<web_sys::HtmlAnchorElement>() {
                anchor.click();
            }
            let _ = web_sys::Url::revoke_object_url(&url);
        }

        fn copy_text(&self, text: &str) -> bool {
            let Some(window) = web_sys::window() else {
                return false;
            };
            let clipboard = window.navigator().clipboard();
            let promise = clipboard.write_text(text);
            wasm_bindgen_futures::spawn_local(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
            });
            true
        }

        fn open_external(&self, url: &str) {
            if let Some(window) = web_sys::window() {
                let _ = window.open_with_url_and_target(url, "_blank");
            }
        }

        fn notify(&self, title: &str, body: &str) {
            if web_sys::window().is_none() {
                return;
            }
            let _ = body;
            let _ = web_sys::Notification::new(title);
        }

        fn now_millis(&self) -> f64 {
            js_sys::Date::now()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::Platform;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    pub struct NativePlatform {
        values: Mutex<HashMap<String, String>>,
        prefs_path: Option<PathBuf>,
    }

    impl Default for NativePlatform {
        fn default() -> Self {
            let prefs_path = directories::ProjectDirs::from("org", "wiregate", "WireGate")
                .map(|dirs| dirs.config_dir().join("preferences.json"));
            let values = prefs_path
                .as_deref()
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|bytes| serde_json::from_slice::<HashMap<String, String>>(&bytes).ok())
                .unwrap_or_default();
            Self {
                values: Mutex::new(values),
                prefs_path,
            }
        }
    }

    impl NativePlatform {
        fn persist(&self) {
            let Some(path) = self.prefs_path.as_deref() else {
                return;
            };
            let Ok(bytes) = self
                .values
                .lock()
                .map(|values| serde_json::to_vec_pretty(&*values))
            else {
                return;
            };
            let Ok(bytes) = bytes else {
                return;
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, bytes);
        }
    }

    impl Platform for NativePlatform {
        fn set_theme(&self, theme: &str) {
            let attribute = serde_json::to_string(theme).unwrap_or_else(|_| "\"dark\"".into());
            let script = format!(
                "document.documentElement.setAttribute('data-theme', {attribute});\
                 document.documentElement.setAttribute('data-bs-theme', {attribute});"
            );
            dioxus::document::eval(&script);
            if let Ok(mut values) = self.values.lock() {
                values.insert("wiregate.theme".into(), theme.to_string());
            }
            self.persist();
        }

        fn store_get(&self, key: &str) -> Option<String> {
            self.values
                .lock()
                .ok()
                .and_then(|values| values.get(key).cloned())
        }

        fn store_set(&self, key: &str, value: &str) {
            if let Ok(mut values) = self.values.lock() {
                values.insert(key.to_string(), value.to_string());
            }
            self.persist();
        }

        fn download_bytes(&self, filename: &str, bytes: &[u8], _mime: &str) {
            let mut dialog = rfd::FileDialog::new().set_file_name(filename);
            if let Some(downloads) = directories::UserDirs::new()
                .map(|dirs| dirs.download_dir().map(PathBuf::from))
                .flatten()
            {
                dialog = dialog.set_directory(downloads);
            }
            let Some(target) = dialog.save_file() else {
                return;
            };
            match std::fs::write(&target, bytes) {
                Ok(()) => {
                    let _ = notify_rust::Notification::new()
                        .summary("WireGate download complete")
                        .body(&format!("Saved {}", target.display()))
                        .show();
                }
                Err(error) => {
                    let _ = notify_rust::Notification::new()
                        .summary("WireGate download failed")
                        .body(&error.to_string())
                        .show();
                }
            }
        }

        fn copy_text(&self, text: &str) -> bool {
            arboard::Clipboard::new()
                .and_then(|mut clipboard| clipboard.set_text(text.to_string()))
                .is_ok()
        }

        fn open_external(&self, url: &str) {
            let _ = webbrowser::open(url);
        }

        fn notify(&self, title: &str, body: &str) {
            let _ = notify_rust::Notification::new()
                .summary(title)
                .body(body)
                .show();
        }

        fn now_millis(&self) -> f64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as f64)
                .unwrap_or(0.0)
        }
    }
}
