// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Email delivery, ported from `routes/email_api.py` and
//! `modules/Share/Email.py`.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use minijinja::{Environment, Value as TemplateValue};
use serde_json::{json, Map, Value};
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{ok, ApiError};
use crate::routes::peers::peer_file;
use crate::state::AppState;

#[derive(Debug, Clone)]
struct SmtpSettings {
    server: String,
    port: u16,
    encryption: String,
    username: String,
    password: String,
    send_from: String,
}

impl SmtpSettings {
    fn load(state: &AppState) -> Self {
        let dashboard = &state.dashboard;
        Self {
            server: dashboard.get_string("Email", "server"),
            port: dashboard.get_string("Email", "port").parse().unwrap_or(0),
            encryption: dashboard.get_string("Email", "encryption"),
            username: dashboard.get_string("Email", "username"),
            password: dashboard.get_string("Email", "email_password"),
            send_from: dashboard.get_string("Email", "send_from"),
        }
    }

    fn ready(&self) -> bool {
        !self.server.is_empty()
            && self.port > 0
            && !self.encryption.is_empty()
            && !self.username.is_empty()
            && !self.password.is_empty()
    }
}

fn text(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub async fn email_ready(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
) -> Json<ApiResponse<Value>> {
    let ready = SmtpSettings::load(&state).ready();
    Json(ApiResponse {
        status: ready,
        message: None,
        data: None,
        error: None,
    })
}

fn template_environment() -> Environment<'static> {
    let mut environment = Environment::new();
    environment.set_auto_escape_callback(|name| {
        if name.ends_with(".html") || name.ends_with(".xml") {
            minijinja::AutoEscape::Html
        } else {
            minijinja::AutoEscape::None
        }
    });
    environment
}

fn render_body(
    state: &AppState,
    body: &str,
    configuration_name: Option<&str>,
    peer_id: Option<&str>,
) -> Option<(String, Value)> {
    let configuration_name = configuration_name?;
    let peer_id = peer_id?;
    let config = state.configuration(configuration_name)?;
    let peer = config
        .peers
        .iter()
        .chain(config.restricted_peers.iter())
        .find(|peer| peer.id == peer_id || peer.name == peer_id)?;
    let download = peer_file(&config, peer);
    let peer_json = serde_json::to_value(peer.to_dto()).ok()?;
    let environment = template_environment();
    let template = environment.template_from_str(body).ok()?;
    let mut context = std::collections::BTreeMap::new();
    context.insert("peer", TemplateValue::from_serialize(&peer_json));
    context.insert(
        "configurationFile",
        TemplateValue::from_serialize(&download),
    );
    let rendered = template.render(context).ok()?;
    Some((rendered, download))
}

pub async fn email_send(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let object = body.as_object().cloned().unwrap_or_default();
    let receiver = text(&object, "Receiver");
    let subject = text(&object, "Subject");
    let mut body_text = text(&object, "Body");
    let include_attachment = object
        .get("IncludeAttachment")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let configuration_name = object
        .get("ConfigurationName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let peer_id = object
        .get("Peer")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());

    let mut attachment: Option<(String, String)> = None;
    if let (Some(configuration), Some(peer)) = (configuration_name, peer_id) {
        if let Some((rendered, download)) =
            render_body(&state, &body_text, Some(configuration), Some(peer))
        {
            body_text = rendered;
            let file_name = download
                .get("fileName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let file_data = download
                .get("file")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            attachment = Some((file_name, file_data));
        }
    }

    let settings = SmtpSettings::load(&state);
    match send_message(
        &settings,
        &receiver,
        &subject,
        &body_text,
        include_attachment.then_some(attachment).flatten(),
    )
    .await
    {
        Ok(()) => Ok(Json(crate::error::ok_message("", Value::Null))),
        Err(error) => Ok(Json(ApiResponse {
            status: false,
            message: Some(error),
            data: None,
            error: None,
        })),
    }
}

async fn send_message(
    settings: &SmtpSettings,
    receiver: &str,
    subject: &str,
    body: &str,
    attachment: Option<(String, String)>,
) -> Result<(), String> {
    if !settings.ready() {
        return Err("SMTP not configured".into());
    }
    let from: Mailbox = settings
        .send_from
        .parse()
        .map_err(|error| format!("Invalid sender address: {error}"))?;
    let to: Mailbox = receiver
        .parse()
        .map_err(|error| format!("Invalid receiver address: {error}"))?;
    let message_builder = Message::builder().from(from).to(to).subject(subject);
    let mut multipart = MultiPart::mixed().singlepart(SinglePart::plain(body.to_string()));
    if let Some((name, data)) = attachment {
        multipart = multipart.singlepart(Attachment::new(name).body(
            data.into_bytes(),
            ContentType::parse("application/octet-stream").unwrap(),
        ));
    }
    let message = message_builder
        .multipart(multipart)
        .map_err(|error| format!("Failed to build message: {error}"))?;

    let builder = if settings.encryption.eq_ignore_ascii_case("starttls") {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&settings.server)
            .map_err(|error| format!("Invalid SMTP server: {error}"))?
    } else if settings.encryption.eq_ignore_ascii_case("none")
        || settings.encryption.eq_ignore_ascii_case("plain")
    {
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.server)
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.server)
            .map_err(|error| format!("Invalid SMTP server: {error}"))?
    };
    let mut builder = builder.port(settings.port);
    if !settings.username.is_empty() || !settings.password.is_empty() {
        builder = builder.credentials(Credentials::new(
            settings.username.clone(),
            settings.password.clone(),
        ));
    }
    let transport = builder.build();
    transport
        .send(message)
        .await
        .map(|_| ())
        .map_err(|error| format!("Send failed | Reason: {error}"))
}

pub async fn email_preview_body(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let object = body.as_object().cloned().unwrap_or_default();
    let template = text(&object, "Body");
    if template.is_empty() {
        return Ok(Json(crate::error::fail("Nothing to preview")));
    }
    let configuration = object
        .get("ConfigurationName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let peer = object
        .get("Peer")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let (Some(configuration), Some(peer)) = (configuration, peer) else {
        return Ok(Json(crate::error::fail(
            "Please specify configuration and peer",
        )));
    };
    if state.configuration(configuration).is_none() {
        return Ok(Json(crate::error::fail(
            "Please specify configuration and peer",
        )));
    }
    match render_body(&state, &template, Some(configuration), Some(peer)) {
        Some((rendered, _)) => Ok(Json(ok(json!(rendered)))),
        None => Ok(Json(crate::error::fail("Peer does not exist"))),
    }
}
