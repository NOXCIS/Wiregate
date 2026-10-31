// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Browser HTTP and WebSocket backend.

use futures::{SinkExt, StreamExt};
use gloo_net::http::{Method, Request, RequestBuilder};
use gloo_net::websocket::futures::WebSocket as GlooWebSocket;
use gloo_net::websocket::Message;
use wasm_bindgen::JsValue;
use web_sys::RequestCredentials;

use crate::{ApiError, ApiMethod, RawResponse};

fn method(method: ApiMethod) -> Method {
    match method {
        ApiMethod::Get => Method::GET,
        ApiMethod::Post => Method::POST,
        ApiMethod::Put => Method::PUT,
        ApiMethod::Delete => Method::DELETE,
    }
}

fn builder(http_method: Method, url: &str, headers: &[(String, String)]) -> RequestBuilder {
    let mut builder = RequestBuilder::new(url)
        .method(http_method)
        .credentials(RequestCredentials::Include);
    for (key, value) in headers {
        builder = builder.header(key, value);
    }
    builder
}

pub(crate) async fn send(
    method_kind: ApiMethod,
    url: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
) -> Result<RawResponse, ApiError> {
    let request = builder(method(method_kind), url, headers);
    let request = if let Some(body) = body {
        let text = String::from_utf8(body)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        request
            .body(JsValue::from_str(&text))
            .map_err(|error| ApiError::Network(error.to_string()))?
    } else {
        request
            .build()
            .map_err(|error| ApiError::Network(error.to_string()))?
    };
    let response = request
        .send()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let status = response.status();
    let body = response
        .binary()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    Ok(RawResponse { status, body })
}

pub(crate) async fn send_multipart(
    url: &str,
    headers: &[(String, String)],
    field: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<RawResponse, ApiError> {
    let form = web_sys::FormData::new().map_err(|error| ApiError::Network(format!("{error:?}")))?;
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::new();
    parts.push(&array);
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)
        .map_err(|error| ApiError::Network(format!("{error:?}")))?;
    form.append_with_blob_and_filename(field, &blob, filename)
        .map_err(|error| ApiError::Network(format!("{error:?}")))?;
    let mut request = Request::post(url);
    request = request.credentials(RequestCredentials::Include);
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("content-type") {
            continue;
        }
        request = request.header(key, value);
    }
    let request = request
        .body(form)
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let response = request
        .send()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let status = response.status();
    let body = response
        .binary()
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    Ok(RawResponse { status, body })
}

pub struct BrowserWebSocket {
    socket: Option<GlooWebSocket>,
}

impl BrowserWebSocket {
    pub(crate) async fn connect(url: &str) -> Result<Self, ApiError> {
        let socket =
            GlooWebSocket::open(url).map_err(|error| ApiError::WebSocket(format!("{error:?}")))?;
        Ok(Self {
            socket: Some(socket),
        })
    }

    pub(crate) async fn send_text(&mut self, text: &str) -> Result<(), ApiError> {
        let Some(socket) = self.socket.as_mut() else {
            return Err(ApiError::WebSocket("socket closed".into()));
        };
        socket
            .send(Message::Text(text.to_string()))
            .await
            .map_err(|error| ApiError::WebSocket(format!("{error:?}")))
    }

    pub(crate) async fn next_text(&mut self) -> Option<String> {
        let socket = self.socket.as_mut()?;
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return Some(text),
                Some(Ok(Message::Bytes(bytes))) => {
                    return String::from_utf8(bytes).ok();
                }
                Some(Err(_)) | None => return None,
            }
        }
    }

    pub(crate) async fn close(&mut self) {
        if let Some(socket) = self.socket.take() {
            let _ = socket.close(None, None);
        }
    }
}
