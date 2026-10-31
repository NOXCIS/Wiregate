// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Client used by the browser (WASM) and desktop builds.
//!
//! The dashboard contract is deliberately kept as JSON envelopes so the same
//! code can talk to old and new WireGate servers. Session cookies are handled
//! by the platform HTTP stack; CSRF tokens are fetched lazily and retried once.

use std::sync::{Arc, RwLock};

use serde_json::Value;
use url::Url;
use wiregate_types::JsonResponse;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

/// Public API key header used by WireGate for machine-to-machine access.
pub const API_KEY_HEADER: &str = "wg-dashboard-apikey";
/// CSRF header required for authenticated state-changing requests.
pub const CSRF_HEADER: &str = "X-CSRF-Token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiMethod {
    Get,
    Post,
    Put,
    Delete,
}

impl ApiMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }

    pub fn mutating(self) -> bool {
        !matches!(self, Self::Get)
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ApiError {
    #[error("not authenticated")]
    Unauthorized,
    #[error("forbidden")]
    Forbidden,
    #[error("locked: {0}")]
    Locked(String),
    #[error("rate limited")]
    RateLimited(Option<f64>),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("websocket error: {0}")]
    WebSocket(String),
}

impl ApiError {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }

    pub fn message(&self) -> String {
        self.to_string()
    }
}

pub type ApiResult = Result<JsonResponse, ApiError>;

/// TLS trust overrides for native profiles. `ca_pem` augments the platform
/// roots (it does not replace them), so public and private servers can be
/// reached from the same profile. `insecure` is deliberately explicit and
/// should only be used for throwaway lab deployments.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeTls {
    pub insecure: bool,
    pub ca_pem: Option<String>,
    /// SHA-256 fingerprint of the server leaf certificate. Populated by the
    /// desktop trust-on-first-use flow after the operator confirms it.
    pub pinned_sha256: Option<String>,
}

/// A platform-neutral response from the HTTP backend.
pub(crate) struct RawResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A single dashboard WebSocket. The server authenticates with cookies or the
/// API key header, then speaks a small JSON channel protocol.
pub enum WsConnection {
    #[cfg(target_arch = "wasm32")]
    Web(web::BrowserWebSocket),
    #[cfg(not(target_arch = "wasm32"))]
    Native(native::NativeWebSocket),
}

impl WsConnection {
    pub async fn send_json(&mut self, payload: &Value) -> Result<(), ApiError> {
        let text = serde_json::to_string(payload)
            .map_err(|error| ApiError::WebSocket(error.to_string()))?;
        match self {
            #[cfg(target_arch = "wasm32")]
            Self::Web(socket) => socket.send_text(&text).await,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Native(socket) => socket.send_text(&text).await,
        }
    }

    pub async fn next_json(&mut self) -> Option<Value> {
        let text = match self {
            #[cfg(target_arch = "wasm32")]
            Self::Web(socket) => socket.next_text().await?,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Native(socket) => socket.next_text().await?,
        };
        serde_json::from_str(&text).ok()
    }

    pub async fn close(&mut self) {
        match self {
            #[cfg(target_arch = "wasm32")]
            Self::Web(socket) => socket.close().await,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Native(socket) => socket.close().await,
        }
    }
}

impl PartialEq for ApiClient {
    fn eq(&self, other: &Self) -> bool {
        self.base_url == other.base_url
    }
}

#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    api_key: Arc<RwLock<Option<String>>>,
    csrf_token: Arc<RwLock<Option<String>>>,
    #[cfg(target_arch = "wasm32")]
    _private: (),
    #[cfg(not(target_arch = "wasm32"))]
    http: reqwest::Client,
    #[cfg(not(target_arch = "wasm32"))]
    jar: Arc<reqwest::cookie::Jar>,
    #[cfg(not(target_arch = "wasm32"))]
    tls: NativeTls,
}

impl ApiClient {
    /// Browser client for the current origin.
    #[cfg(target_arch = "wasm32")]
    pub fn browser() -> Self {
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default();
        Self::new(origin)
    }

    /// Native client with a cookie jar and platform trust roots.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn native(base_url: impl Into<String>) -> Self {
        let target = normalize_base(base_url.into());
        Self::native_with_tls(target.clone(), NativeTls::default())
            .unwrap_or_else(|_| Self::native_unchecked(target))
    }

    /// Native client that accepts any certificate. Kept for the explicit lab
    /// profile path; the profile UI warns whenever it is selected.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn native_insecure(base_url: impl Into<String>) -> Self {
        let target = normalize_base(base_url.into());
        Self::native_with_tls(
            target.clone(),
            NativeTls {
                insecure: true,
                ca_pem: None,
                pinned_sha256: None,
            },
        )
        .unwrap_or_else(|_| Self::native_unchecked(target))
    }

    /// Native client with an optional custom CA certificate and an explicit
    /// insecure escape hatch. The CA PEM is added on top of the built-in
    /// trust anchors and is also reused for live-update WebSockets.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn native_with_tls(base_url: impl Into<String>, tls: NativeTls) -> Result<Self, ApiError> {
        let base_url = normalize_base(base_url.into());
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let mut builder = reqwest::Client::builder().cookie_provider(jar.clone());
        if let Some(config) = native_tls_config(&tls)? {
            builder = builder.use_preconfigured_tls((*config).clone());
        }
        let http = builder
            .build()
            .map_err(|error| ApiError::Network(format!("unable to build HTTPS client: {error}")))?;
        Ok(Self {
            base_url,
            api_key: Arc::new(RwLock::new(None)),
            csrf_token: Arc::new(RwLock::new(None)),
            http,
            jar,
            tls,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn native_unchecked(base_url: String) -> Self {
        Self {
            base_url: normalize_base(base_url),
            api_key: Arc::new(RwLock::new(None)),
            csrf_token: Arc::new(RwLock::new(None)),
            http: reqwest::Client::new(),
            jar: Arc::new(reqwest::cookie::Jar::default()),
            tls: NativeTls::default(),
        }
    }

    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url = normalize_base(base_url.into());
        Self {
            base_url,
            api_key: Arc::new(RwLock::new(None)),
            csrf_token: Arc::new(RwLock::new(None)),
            #[cfg(target_arch = "wasm32")]
            _private: (),
            #[cfg(not(target_arch = "wasm32"))]
            http: reqwest::Client::new(),
            #[cfg(not(target_arch = "wasm32"))]
            jar: Arc::new(reqwest::cookie::Jar::default()),
            #[cfg(not(target_arch = "wasm32"))]
            tls: NativeTls::default(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn set_base_url(&mut self, base_url: impl Into<String>) {
        self.base_url = normalize_base(base_url.into());
        if let Ok(mut token) = self.csrf_token.write() {
            *token = None;
        }
    }

    pub fn set_api_key(&self, key: Option<String>) {
        if let Ok(mut slot) = self.api_key.write() {
            *slot = key.filter(|value| !value.trim().is_empty());
        }
    }

    pub fn api_key(&self) -> Option<String> {
        self.api_key.read().ok().and_then(|slot| slot.clone())
    }

    pub fn clear_csrf(&self) {
        if let Ok(mut slot) = self.csrf_token.write() {
            *slot = None;
        }
    }

    fn url(&self, path: &str, query: &[(&str, String)]) -> String {
        let mut url = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!(
                "{}/{}",
                self.base_url.trim_end_matches('/'),
                path.trim_start_matches('/')
            )
        };
        if !query.is_empty() {
            if let Ok(mut parsed) = Url::parse(&url) {
                {
                    let mut pairs = parsed.query_pairs_mut();
                    for (key, value) in query {
                        pairs.append_pair(key, value);
                    }
                }
                url = parsed.to_string();
            }
        }
        url
    }

    fn csrf_cached(&self) -> Option<String> {
        self.csrf_token.read().ok().and_then(|slot| slot.clone())
    }

    async fn fetch_csrf(&self) -> Result<String, ApiError> {
        if let Some(token) = self.csrf_cached() {
            return Ok(token);
        }
        let response = self
            .raw_request(ApiMethod::Get, "/api/csrf-token", &[], None, None)
            .await?;
        let envelope = parse_envelope(response)?;
        let token = envelope
            .data
            .as_ref()
            .and_then(|data| data.get("csrf_token"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ApiError::InvalidResponse("missing csrf_token".into()))?;
        if let Ok(mut slot) = self.csrf_token.write() {
            *slot = Some(token.clone());
        }
        Ok(token)
    }

    pub async fn request(
        &self,
        method: ApiMethod,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> ApiResult {
        let mut attempted_refresh = false;
        loop {
            let token = if method.mutating() {
                Some(self.fetch_csrf().await?)
            } else {
                None
            };
            let response = self
                .raw_request(method, path, query, body.clone(), token.as_deref())
                .await?;
            if response.status == 403 && method.mutating() && !attempted_refresh {
                let text = String::from_utf8_lossy(&response.body).to_lowercase();
                if text.contains("csrf") {
                    self.clear_csrf();
                    attempted_refresh = true;
                    continue;
                }
            }
            return parse_envelope(response);
        }
    }

    pub async fn get(&self, path: &str) -> ApiResult {
        self.request(ApiMethod::Get, path, &[], None).await
    }

    pub async fn get_query(&self, path: &str, query: &[(&str, &str)]) -> ApiResult {
        let owned = query
            .iter()
            .map(|(key, value)| (*key, (*value).to_string()))
            .collect::<Vec<_>>();
        self.request(ApiMethod::Get, path, &owned, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> ApiResult {
        self.request(ApiMethod::Post, path, &[], Some(body)).await
    }

    pub async fn put(&self, path: &str, body: Value) -> ApiResult {
        self.request(ApiMethod::Put, path, &[], Some(body)).await
    }

    pub async fn delete(&self, path: &str, body: Value) -> ApiResult {
        self.request(ApiMethod::Delete, path, &[], Some(body)).await
    }

    pub async fn download(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>, ApiError> {
        let owned = query
            .iter()
            .map(|(key, value)| (*key, (*value).to_string()))
            .collect::<Vec<_>>();
        let response = self
            .raw_request(ApiMethod::Get, path, &owned, None, None)
            .await?;
        if response.status == 401 {
            return Err(ApiError::Unauthorized);
        }
        if response.status == 429 {
            return Err(ApiError::RateLimited(None));
        }
        if !(200..300).contains(&response.status) {
            return Err(ApiError::Http {
                status: response.status,
                message: String::from_utf8_lossy(&response.body).to_string(),
            });
        }
        Ok(response.body)
    }

    pub async fn upload(
        &self,
        path: &str,
        field: &str,
        filename: &str,
        bytes: Vec<u8>,
    ) -> ApiResult {
        let mut attempted_refresh = false;
        loop {
            let token = self.fetch_csrf().await?;
            let response = self
                .raw_upload(path, field, filename, bytes.clone(), Some(&token))
                .await?;
            if response.status == 403 && !attempted_refresh {
                let text = String::from_utf8_lossy(&response.body).to_lowercase();
                if text.contains("csrf") {
                    self.clear_csrf();
                    attempted_refresh = true;
                    continue;
                }
            }
            return parse_envelope(response);
        }
    }

    /// Build a rustls configuration for live updates when the profile
    /// overrides trust. `None` means tungstenite's default webpki roots.
    #[cfg(not(target_arch = "wasm32"))]
    fn websocket_tls(&self) -> Option<Arc<rustls::ClientConfig>> {
        native_tls_config(&self.tls).ok().flatten()
    }

    /// Open the dashboard live-update channel.
    pub async fn websocket(&self, path: &str) -> Result<WsConnection, ApiError> {
        let mut url = Url::parse(&format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        ))
        .map_err(|error| ApiError::WebSocket(error.to_string()))?;
        let scheme = match url.scheme() {
            "https" => "wss",
            "http" => "ws",
            other => other,
        }
        .to_string();
        url.set_scheme(&scheme)
            .map_err(|_| ApiError::WebSocket("invalid websocket URL".into()))?;

        #[cfg(target_arch = "wasm32")]
        {
            let socket = web::BrowserWebSocket::connect(url.as_str()).await?;
            Ok(WsConnection::Web(socket))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use reqwest::cookie::CookieStore;
            let cookie = self
                .jar
                .cookies(&Url::parse(&self.base_url).unwrap_or(url.clone()))
                .map(|value: reqwest::header::HeaderValue| {
                    value.to_str().unwrap_or_default().to_string()
                });
            let socket = native::NativeWebSocket::connect(
                url.as_str(),
                cookie.as_deref(),
                self.api_key().as_deref(),
                self.websocket_tls(),
            )
            .await?;
            Ok(WsConnection::Native(socket))
        }
    }

    async fn raw_request(
        &self,
        method: ApiMethod,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
        csrf: Option<&str>,
    ) -> Result<RawResponse, ApiError> {
        let url = self.url(path, query);
        let body = body
            .map(|value| serde_json::to_vec(&value))
            .transpose()
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        let headers = self.headers(method, csrf, body.is_some());
        #[cfg(target_arch = "wasm32")]
        {
            web::send(method, &url, &headers, body).await
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::send(&self.http, method, &url, &headers, body, "application/json").await
        }
    }

    async fn raw_upload(
        &self,
        path: &str,
        field: &str,
        filename: &str,
        bytes: Vec<u8>,
        csrf: Option<&str>,
    ) -> Result<RawResponse, ApiError> {
        let url = self.url(path, &[]);
        let headers = self.headers(ApiMethod::Post, csrf, true);
        #[cfg(target_arch = "wasm32")]
        {
            web::send_multipart(&url, &headers, field, filename, &bytes).await
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            native::send_multipart(&self.http, &url, &headers, field, filename, bytes).await
        }
    }

    fn headers(
        &self,
        method: ApiMethod,
        csrf: Option<&str>,
        has_body: bool,
    ) -> Vec<(String, String)> {
        let mut headers = Vec::with_capacity(4);
        if has_body {
            headers.push(("content-type".into(), "application/json".into()));
        }
        headers.push(("accept".into(), "application/json".into()));
        if let Some(key) = self.api_key() {
            headers.push((API_KEY_HEADER.into(), key));
        }
        if method.mutating() {
            if let Some(token) = csrf {
                headers.push((CSRF_HEADER.into(), token.to_string()));
            }
        }
        headers
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native_tls_config(tls: &NativeTls) -> Result<Option<Arc<rustls::ClientConfig>>, ApiError> {
    let pinned = match tls.pinned_sha256.as_deref() {
        Some(value) if !value.trim().is_empty() => {
            Some(parse_fingerprint(value).ok_or_else(|| {
                ApiError::InvalidResponse("invalid pinned certificate fingerprint".into())
            })?)
        }
        _ => None,
    };
    if !tls.insecure && pinned.is_none() && tls.ca_pem.is_none() {
        return Ok(None);
    }
    let mut config = if tls.insecure {
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCertificate))
            .with_no_client_auth()
    } else if let Some(fingerprint) = pinned {
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCertificateVerifier {
                fingerprint,
                provider: Arc::new(rustls::crypto::ring::default_provider()),
            }))
            .with_no_client_auth()
    } else {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(pem) = tls.ca_pem.as_deref().filter(|pem| !pem.trim().is_empty()) {
            let mut added = 0usize;
            for certificate in rustls_pemfile::certs(&mut pem.as_bytes()).flatten() {
                if roots.add(certificate).is_ok() {
                    added += 1;
                }
            }
            if added == 0 {
                return Err(ApiError::InvalidResponse(
                    "CA file did not contain a usable certificate".into(),
                ));
            }
        }
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth()
    };
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Some(Arc::new(config)))
}

/// Certificate fingerprint used by the desktop trust-on-first-use flow.
/// Fetches the leaf certificate and returns a SHA-256 fingerprint in the
/// conventional colon-separated uppercase hex form.
#[cfg(not(target_arch = "wasm32"))]
pub async fn probe_tls_fingerprint(base_url: &str) -> Result<String, ApiError> {
    let url = Url::parse(base_url)
        .map_err(|error| ApiError::InvalidResponse(format!("invalid server URL: {error}")))?;
    if url.scheme() != "https" {
        return Err(ApiError::InvalidResponse(
            "certificate trust only applies to https:// servers".into(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| ApiError::InvalidResponse("server URL has no host".into()))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let stream = tokio::net::TcpStream::connect((host, port))
        .await
        .map_err(|error| ApiError::Network(error.to_string()))?;
    let mut config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCertificate))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| ApiError::InvalidResponse("invalid TLS server name".into()))?;
    let stream = connector
        .connect(server_name, stream)
        .await
        .map_err(|error| ApiError::Network(format!("TLS handshake failed: {error}")))?;
    let certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .ok_or_else(|| ApiError::Network("server did not present a certificate".into()))?;
    Ok(fingerprint_of(certificate.as_ref()))
}

#[cfg(not(target_arch = "wasm32"))]
fn fingerprint_of(certificate: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(certificate);
    digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_fingerprint(value: &str) -> Option<Vec<u8>> {
    let compact = value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != ':')
        .collect::<String>();
    if compact.len() != 64
        || !compact
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return None;
    }
    (0..compact.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&compact[index..index + 2], 16).ok())
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct AcceptAnyServerCertificate;

#[cfg(not(target_arch = "wasm32"))]
impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct PinnedCertificateVerifier {
    fingerprint: Vec<u8>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

#[cfg(not(target_arch = "wasm32"))]
impl rustls::client::danger::ServerCertVerifier for PinnedCertificateVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(end_entity.as_ref());
        if digest.as_slice() == self.fingerprint.as_slice() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "server certificate does not match the pinned fingerprint".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn normalize_base(base: String) -> String {
    let trimmed = base.trim().trim_end_matches('/').to_string();
    if trimmed.is_empty() {
        "http://127.0.0.1:6060".to_string()
    } else {
        trimmed
    }
}

fn parse_envelope(response: RawResponse) -> ApiResult {
    if response.status == 401 {
        return Err(ApiError::Unauthorized);
    }
    if response.status == 429 {
        let retry_after = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|value| {
                value
                    .get("data")
                    .and_then(|data| data.get("retry_after"))
                    .and_then(Value::as_f64)
            });
        return Err(ApiError::RateLimited(retry_after));
    }
    if response.status == 423 {
        let message = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Account temporarily locked".to_string());
        return Err(ApiError::Locked(message));
    }
    if response.status == 403 {
        return Err(ApiError::Forbidden);
    }
    let parsed = serde_json::from_slice::<JsonResponse>(&response.body);
    match parsed {
        Ok(envelope) => Ok(envelope),
        Err(error) => {
            if !(200..300).contains(&response.status) {
                Err(ApiError::Http {
                    status: response.status,
                    message: String::from_utf8_lossy(&response.body).to_string(),
                })
            } else {
                Err(ApiError::InvalidResponse(format!(
                    "{error}: {}",
                    String::from_utf8_lossy(&response.body)
                )))
            }
        }
    }
}

/// Extract a user-facing message from an API envelope or transport error.
pub fn message_from(result: &ApiResult) -> String {
    match result {
        Ok(envelope) => envelope
            .message
            .clone()
            .or_else(|| envelope.error.clone())
            .unwrap_or_else(|| {
                if envelope.status {
                    "OK".to_string()
                } else {
                    "Request failed".to_string()
                }
            }),
        Err(error) => error.message(),
    }
}

pub fn as_bool(value: &Value) -> bool {
    value
        .as_bool()
        .or_else(|| value.as_i64().map(|number| number != 0))
        .unwrap_or(false)
}

pub fn as_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn as_i64(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0)
}

pub fn as_f64(value: &Value) -> f64 {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0.0)
}
