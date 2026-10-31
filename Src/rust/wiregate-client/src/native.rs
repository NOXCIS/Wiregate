// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Native HTTP and WebSocket backend used by the desktop application.

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::{ApiError, ApiMethod, RawResponse};

pub(crate) async fn send(
    client: &reqwest::Client,
    method: ApiMethod,
    url: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
    content_type: &str,
) -> Result<RawResponse, ApiError> {
    let method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let mut request = client.request(method, url);
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("content-type") {
            continue;
        }
        request = request.header(key, value);
    }
    if body.is_some() {
        request = request.header("content-type", content_type);
    }
    if let Some(body) = body {
        request = request.body(body);
    }
    let response = request
        .send()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .bytes()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?
        .to_vec();
    Ok(RawResponse { status, body })
}

pub(crate) async fn send_multipart(
    client: &reqwest::Client,
    url: &str,
    headers: &[(String, String)],
    field: &str,
    filename: &str,
    bytes: Vec<u8>,
) -> Result<RawResponse, ApiError> {
    let mut request = client.post(url);
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("content-type") {
            continue;
        }
        request = request.header(key, value);
    }
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
    let form = reqwest::multipart::Form::new().part(field.to_string(), part);
    let response = request
        .multipart(form)
        .send()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .bytes()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?
        .to_vec();
    Ok(RawResponse { status, body })
}

pub struct NativeWebSocket {
    sender: SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, Message>,
    receiver: SplitStream<WebSocketStream<MaybeTlsStream<TcpStream>>>,
}

impl NativeWebSocket {
    pub(crate) async fn connect(
        url: &str,
        cookie: Option<&str>,
        api_key: Option<&str>,
        tls: Option<std::sync::Arc<rustls::ClientConfig>>,
    ) -> Result<Self, ApiError> {
        let mut request = url
            .into_client_request()
            .map_err(|error| ApiError::WebSocket(error.to_string()))?;
        if let Some(cookie) = cookie.filter(|value| !value.is_empty()) {
            request.headers_mut().insert(
                "cookie",
                cookie
                    .parse()
                    .map_err(|_| ApiError::WebSocket("invalid session cookie".into()))?,
            );
        }
        if let Some(api_key) = api_key.filter(|value| !value.is_empty()) {
            request.headers_mut().insert(
                crate::API_KEY_HEADER,
                api_key
                    .parse()
                    .map_err(|_| ApiError::WebSocket("invalid API key".into()))?,
            );
        }
        let connector = tls.map(Connector::Rustls);
        let (socket, _response) =
            tokio_tungstenite::connect_async_tls_with_config(request, None, false, connector)
                .await
                .map_err(|error| ApiError::WebSocket(error.to_string()))?;
        let (sender, receiver) = socket.split();
        Ok(Self { sender, receiver })
    }

    pub(crate) async fn send_text(&mut self, text: &str) -> Result<(), ApiError> {
        self.sender
            .send(Message::Text(text.to_string().into()))
            .await
            .map_err(|error| ApiError::WebSocket(error.to_string()))
    }

    pub(crate) async fn next_text(&mut self) -> Option<String> {
        while let Some(message) = self.receiver.next().await {
            match message {
                Ok(Message::Text(text)) => return Some(text.to_string()),
                Ok(Message::Binary(bytes)) => {
                    return String::from_utf8(bytes.to_vec()).ok();
                }
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => continue,
            }
        }
        None
    }

    pub(crate) async fn close(&mut self) {
        let _ = self.sender.close().await;
    }
}
