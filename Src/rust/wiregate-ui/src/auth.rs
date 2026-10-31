// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::sync::Arc;

use dioxus::prelude::*;
use serde_json::{json, Value};
use wiregate_client::{ApiClient, ApiError};

use crate::api;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Loading,
    Anonymous,
    Authenticated,
    Setup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    Authenticated,
    NeedsTotp,
    Setup,
}

#[derive(Clone)]
pub struct ApiContext {
    pub client: Arc<ApiClient>,
}

impl ApiContext {
    pub fn new(client: Arc<ApiClient>) -> Self {
        Self { client }
    }
}

#[derive(Clone)]
pub struct Auth {
    pub api: Arc<ApiClient>,
    pub state: Signal<SessionState>,
    pub dashboard: Signal<Option<Value>>,
    pub username: Signal<String>,
    pub theme: Signal<String>,
    pub language: Signal<String>,
    pub last_error: Signal<Option<String>>,
}

impl Auth {
    pub fn new(api: Arc<ApiClient>) -> Self {
        Self {
            api,
            state: Signal::new(SessionState::Loading),
            dashboard: Signal::new(None),
            username: Signal::new(String::new()),
            theme: Signal::new("dark".to_string()),
            language: Signal::new("en".to_string()),
            last_error: Signal::new(None),
        }
    }

    pub async fn bootstrap(&mut self) {
        let result = self.api.get(api::VALIDATE_AUTH).await;
        match result {
            Ok(envelope) if envelope.status => {
                self.api.clear_csrf();
                if let Err(error) = self.refresh_dashboard().await {
                    self.last_error.set(Some(error));
                    self.state.set(SessionState::Anonymous);
                    return;
                }
                self.state.set(self.detect_state());
            }
            Ok(_) => {
                self.state.set(SessionState::Anonymous);
            }
            Err(ApiError::Unauthorized) | Err(ApiError::Forbidden) => {
                self.state.set(SessionState::Anonymous);
            }
            Err(error) => {
                self.last_error.set(Some(error.message()));
                self.state.set(SessionState::Anonymous);
            }
        }
    }

    pub async fn refresh_dashboard(&mut self) -> Result<Value, String> {
        let envelope = self
            .api
            .get(api::DASHBOARD_CONFIG)
            .await
            .map_err(|error| error.message())?;
        if !envelope.status {
            return Err(envelope
                .message
                .unwrap_or_else(|| "Unable to load dashboard configuration".into()));
        }
        let data = envelope.data.unwrap_or(Value::Null);
        let theme = api::string_at(&data, &["Server", "dashboard_theme"]);
        if !theme.is_empty() {
            self.theme.set(theme);
        }
        let language = api::string_at(&data, &["Server", "dashboard_language"]);
        if !language.is_empty() {
            self.language.set(language);
        }
        let username = api::string_at(&data, &["Account", "username"]);
        if !username.is_empty() {
            self.username.set(username);
        }
        self.dashboard.set(Some(data.clone()));
        Ok(data)
    }

    pub fn detect_state(&self) -> SessionState {
        let welcome = self
            .dashboard
            .read()
            .as_ref()
            .map(|data| api::bool_at(data, &["Other", "welcome_session"]))
            .unwrap_or(false);
        if welcome {
            SessionState::Setup
        } else {
            SessionState::Authenticated
        }
    }

    pub async fn sign_in(
        &mut self,
        username: String,
        password: String,
        totp: String,
    ) -> Result<LoginOutcome, String> {
        let envelope = self
            .api
            .post(
                api::AUTHENTICATE,
                json!({ "username": username, "password": password, "totp": totp }),
            )
            .await
            .map_err(|error| error.message())?;
        if !envelope.status {
            let message = envelope
                .message
                .unwrap_or_else(|| "Authentication failed".into());
            if message.contains("TOTP code is required") {
                return Ok(LoginOutcome::NeedsTotp);
            }
            return Err(message);
        }
        self.api.clear_csrf();
        self.username.set(username);
        let welcome = envelope
            .data
            .as_ref()
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Err(error) = self.refresh_dashboard().await {
            return Err(error);
        }
        if welcome {
            self.state.set(SessionState::Setup);
            Ok(LoginOutcome::Setup)
        } else {
            self.state.set(SessionState::Authenticated);
            Ok(LoginOutcome::Authenticated)
        }
    }

    pub async fn sign_out(&mut self) {
        let _ = self.api.get(api::SIGNOUT).await;
        self.api.clear_csrf();
        self.dashboard.set(None);
        self.username.set(String::new());
        self.state.set(SessionState::Anonymous);
    }

    pub async fn validate(&mut self) -> bool {
        match self.api.get(api::VALIDATE_AUTH).await {
            Ok(envelope) if envelope.status => true,
            _ => {
                self.state.set(SessionState::Anonymous);
                false
            }
        }
    }

    pub fn is_authenticated(&self) -> bool {
        matches!(
            (self.state)(),
            SessionState::Authenticated | SessionState::Setup
        )
    }

    pub fn refresh_millis(&self) -> u64 {
        let raw = self
            .dashboard
            .read()
            .as_ref()
            .map(|data| api::string_at(data, &["Server", "dashboard_refresh_interval"]))
            .unwrap_or_default();
        raw.parse::<u64>().unwrap_or(60_000).clamp(2_000, 120_000)
    }
}

pub fn use_auth() -> Auth {
    use_context::<Auth>()
}

pub fn use_api() -> Arc<ApiClient> {
    use_context::<ApiContext>().client
}
