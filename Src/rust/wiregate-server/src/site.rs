// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Static Dioxus asset serving and the server-rendered public pages.
//!
//! `/share` and `/privacy` are rendered with `maud`, matching the two pages
//! that are public in the Dioxus client. Everything else falls back to the
//! SPA `index.html` while `/api/*` keeps returning the JSON envelope from
//! `wiregate-api`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine;
use chrono::{NaiveDateTime, Utc};
use maud::{html, Markup, PreEscaped, DOCTYPE};
use qrcode::render::svg;
use qrcode::QrCode;
use rand::RngCore;
use regex::Regex;
use serde_json::Value;
use wiregate_api::routes::peers::peer_file;
use wiregate_api::state::AppState;
use wiregate_store::records;

#[derive(Clone, Debug)]
pub struct SiteConfig {
    /// Root mounted at `/static` (the Python image uses `./static`).
    pub static_root: PathBuf,
    /// Built Dioxus bundle containing `index.html` and `assets/`.
    pub dist_root: PathBuf,
}

impl SiteConfig {
    pub fn discover(explicit_dist: Option<PathBuf>) -> Self {
        let static_root = std::env::var("WIREGATE_STATIC_ROOT")
            .ok()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let dist = explicit_dist
                    .clone()
                    .or_else(|| std::env::var("WIREGATE_DIST_DIR").ok().map(PathBuf::from));
                infer_static_root(dist.as_deref()).unwrap_or_else(|| PathBuf::from("./static"))
            });
        let dist_root = explicit_dist
            .or_else(|| std::env::var("WIREGATE_DIST_DIR").ok().map(PathBuf::from))
            .unwrap_or_else(|| {
                for candidate in [
                    PathBuf::from("/WireGate/static/app/dist"),
                    PathBuf::from("./static/app/dist"),
                    PathBuf::from("./dist"),
                ] {
                    if candidate.join("index.html").is_file() {
                        return candidate;
                    }
                }
                static_root.join("app").join("dist")
            });
        Self {
            static_root,
            dist_root,
        }
    }

    pub fn index_path(&self) -> PathBuf {
        self.dist_root.join("index.html")
    }

    pub fn robots_paths(&self) -> Vec<PathBuf> {
        vec![
            self.static_root
                .join("app")
                .join("public")
                .join("robots.txt"),
            self.static_root.join("robots.txt"),
            self.dist_root.join("robots.txt"),
        ]
    }
}

fn infer_static_root(dist: Option<&Path>) -> Option<PathBuf> {
    let dist = dist?;
    // `.../static/app/dist` -> `.../static`
    let app = dist.parent()?;
    if app.file_name()? != "app" {
        return None;
    }
    app.parent().map(Path::to_path_buf)
}

pub fn build_router(state: Arc<AppState>, config: SiteConfig) -> Router {
    Router::new()
        .route("/", get(index_page))
        .route("/share", get(share_page))
        .route("/privacy", get(privacy_page))
        .route("/robots.txt", get(robots))
        .route("/favicon.ico", get(favicon))
        .route("/static/{*path}", get(static_file))
        .route("/assets/{*path}", get(dist_asset))
        .fallback(spa_fallback)
        .with_state(SiteState {
            app: state,
            config: Arc::new(config),
        })
}

#[derive(Clone)]
struct SiteState {
    app: Arc<AppState>,
    config: Arc<SiteConfig>,
}

async fn index_page(State(site): State<SiteState>, headers: HeaderMap) -> Response {
    serve_index(&site, &headers)
}

async fn spa_fallback(State(site): State<SiteState>, request: Request<Body>) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }
    serve_index(&site, request.headers())
}

fn serve_index(site: &SiteState, headers: &HeaderMap) -> Response {
    let nonce = nonce();
    let path = site.config.index_path();
    match std::fs::read_to_string(&path) {
        Ok(html) => {
            let html = inject_nonce(&html, &nonce);
            html_response(html, StatusCode::OK, &nonce, headers, false)
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "frontend bundle is not available");
            html_response(
                built_in_index().into_string(),
                StatusCode::OK,
                &nonce,
                headers,
                false,
            )
        }
    }
}

async fn share_page(
    State(site): State<SiteState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let share_id = query
        .get("ShareID")
        .or_else(|| query.get("shareid"))
        .map(String::as_str)
        .unwrap_or_default();
    let view = if share_id.is_empty() {
        None
    } else {
        share_view(&site.app, share_id).await
    };
    let markup = render_share(view.as_ref());
    html_response(markup.into_string(), StatusCode::OK, "", &headers, true)
}

async fn share_view(state: &AppState, share_id: &str) -> Option<ShareView> {
    let record = state
        .store
        .get(&records::share_links_table(), share_id)
        .await
        .ok()??;
    if expired(record.get("ExpireDate")) {
        return None;
    }
    let configuration = record.get("Configuration")?.as_str()?;
    let peer_id = record.get("Peer")?.as_str()?;
    let config = state.configuration(configuration)?;
    let peer = config.peers.iter().find(|peer| peer.id == peer_id)?;
    let file = peer_file(&config, peer);
    let text = file.get("file")?.as_str()?.to_string();
    let file_name = file
        .get("fileName")
        .and_then(Value::as_str)
        .unwrap_or("WireGatePeer")
        .to_string();
    let qr = QrCode::new(text.as_bytes()).ok().map(|code| {
        code.render::<svg::Color>()
            .min_dimensions(320, 320)
            .quiet_zone(true)
            .build()
    });
    Some(ShareView {
        text,
        file_name,
        qr_svg: qr,
    })
}

fn expired(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_str) else {
        return false;
    };
    if value.trim().is_empty() {
        return false;
    }
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map(|date| date <= Utc::now().naive_utc())
        .unwrap_or(false)
}

struct ShareView {
    text: String,
    file_name: String,
    qr_svg: Option<String>,
}

fn render_share(view: Option<&ShareView>) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex, nofollow";
                title { "WireGate — Shared peer" }
                style { (SHARE_CSS) }
            }
            body {
                main class="shell" {
                    @match view {
                        None => {
                            div class="invalid" {
                                div class="glyph" aria-hidden="true" { "◇" }
                                h1 { "Oh no…" }
                                p { "This link is either expired or invalid." }
                                a class="button" href="/" { "Back to WireGate" }
                            }
                        }
                        Some(view) => {
                            section class="card" {
                                p class="brand" { "WireGate" }
                                h1 { "Scan the QR code with the WireGuard app" }
                                @if let Some(qr) = &view.qr_svg {
                                    div class="qr" { (PreEscaped(qr)) }
                                } @else {
                                    p class="muted" {
                                        "This configuration is too large to display as a QR code. "
                                        "Download the file instead."
                                    }
                                }
                                p class="muted" {
                                    "or download the " code { ".conf" } " file"
                                }
                                a class="button"
                                  download=(format!("{}.conf", view.file_name))
                                  href=(data_uri(&view.text)) {
                                    "Download " (format!("{}.conf", view.file_name))
                                }
                                details {
                                    summary { "Show configuration" }
                                    pre { (view.text) }
                                }
                            }
                        }
                    }
                    footer {
                        a href="/privacy" { "Privacy" }
                        span { "WireGate is self-hosted. Your data stays on this server." }
                    }
                }
            }
        }
    }
}

const SHARE_CSS: &str = r#"
:root { color-scheme: dark light; --bg:#0c1017; --card:#141b26; --text:#eef4ff; --muted:#9cacbf; --line:#27354a; --accent:#5b8cff; }
* { box-sizing: border-box; }
body { margin:0; min-height:100vh; background:radial-gradient(circle at 20% 0%, #17233a 0, var(--bg) 60%); color:var(--text); font-family:ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif; }
.shell { min-height:100vh; display:flex; flex-direction:column; align-items:center; justify-content:center; padding:2rem 1rem; gap:1.5rem; }
.card, .invalid { width:min(100%, 34rem); background:var(--card); border:1px solid var(--line); border-radius:1.25rem; padding:2rem; box-shadow:0 24px 80px rgba(0,0,0,.35); text-align:center; }
h1 { font-size:clamp(1.25rem,3vw,1.65rem); line-height:1.3; margin:.25rem 0 1.25rem; }
.brand { color:var(--accent); font-weight:700; letter-spacing:.18em; text-transform:uppercase; font-size:.75rem; margin:0; }
.qr { background:#fff; border-radius:1rem; padding:1rem; display:inline-flex; margin:0 auto 1.25rem; max-width:100%; }
.qr svg { width:min(100%, 20rem); height:auto; display:block; }
.muted { color:var(--muted); }
.button { display:inline-flex; align-items:center; justify-content:center; background:var(--accent); color:white; text-decoration:none; padding:.8rem 1.2rem; border-radius:.8rem; font-weight:650; }
.button:hover { filter:brightness(1.08); }
details { margin-top:1.5rem; text-align:left; border-top:1px solid var(--line); padding-top:1rem; }
summary { cursor:pointer; color:var(--muted); }
pre { overflow:auto; background:#0a0f16; border:1px solid var(--line); border-radius:.75rem; padding:1rem; font-size:.8rem; line-height:1.5; }
.invalid .glyph { font-size:6rem; line-height:1; color:var(--line); }
.invalid p { color:var(--muted); margin-bottom:1.5rem; }
footer { display:flex; flex-wrap:wrap; gap:.75rem 1.25rem; justify-content:center; color:var(--muted); font-size:.8rem; }
footer a { color:inherit; }
@media (prefers-color-scheme: light) {
  :root { --bg:#eef3fb; --card:#ffffff; --text:#101827; --muted:#5e6d82; --line:#dbe3ef; }
  body { background:radial-gradient(circle at 20% 0%, #dce8ff 0, var(--bg) 60%); }
  pre { background:#f5f8fd; }
}
"#;

fn data_uri(text: &str) -> String {
    format!(
        "data:text/plain;charset=utf-8;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

async fn privacy_page(headers: HeaderMap) -> Response {
    html_response(
        render_privacy().into_string(),
        StatusCode::OK,
        "",
        &headers,
        false,
    )
}

fn render_privacy() -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "WireGate — Privacy Policy" }
                style { (PRIVACY_CSS) }
            }
            body {
                main class="wrap" {
                    nav { a class="brand" href="/" { "WireGate" } a class="back" href="/signin" { "Back to sign in" } }
                    article {
                        header {
                            h1 { "Privacy Policy" }
                            p class="muted" { "Last updated: November 2, 2025" }
                        }
                        section {
                            h2 { "1. Introduction" }
                            p { "WireGate is a self-hosted VPN dashboard that you run on your own server. This policy explains how WireGate handles data when you use the dashboard." }
                            p { strong { "WireGate is designed to be completely self-hosted." } " All of your data remains on your server and is never transmitted to external servers. The only external communication is a one-way fetch from GitHub to check for available updates (no data is sent)." }
                        }
                        section {
                            h2 { "2. Data Collection" }
                            p { strong { "WireGate does not collect or transmit user data to external servers." } " Information remains on your server:" }
                            ul {
                                li { strong { "Configuration data: " } "WireGuard configurations, peer information, and network settings." }
                                li { strong { "Account information: " } "The dashboard username and password are stored only on your server." }
                                li { strong { "Usage data: " } "Traffic statistics and connection logs remain on your server." }
                                li { strong { "Session information: " } "Authentication tokens and session state are stored locally." }
                            }
                            p { "WireGate does not use analytics, tracking pixels, or any mechanism that sends information to third parties." }
                        }
                        section {
                            h2 { "3. External Communications" }
                            h3 { "3.1 Update status checks" }
                            p { "WireGate checks for software updates by fetching public version information from GitHub. The comparison happens on your server; your version, configuration, and any other information are never sent to external servers." }
                            h3 { "3.2 Third-party integrations" }
                            p { "WireGate may optionally integrate with services such as OpenStreetMap if you explicitly configure them. Those services have their own privacy policies, and any data sent to them is sent at your discretion." }
                        }
                        section {
                            h2 { "4. Data Storage and Security" }
                            p { "You control where data is stored, how it is backed up, retention, and access controls." }
                            p { "Security features include encrypted session tokens, rate limiting and brute-force protection, CSRF protection, security headers, and optional TOTP two-factor authentication." }
                        }
                        section {
                            h2 { "5. Your Control" }
                            ul {
                                li { strong { "Full access: " } "view, modify, or delete any data stored by WireGate." }
                                li { strong { "Export: " } "export configuration data at any time." }
                                li { strong { "Backup: " } "control backup and retention policies." }
                                li { strong { "Deletion: " } "delete data by removing the installation or database." }
                            }
                        }
                        section {
                            h2 { "6. Cookies and Local Storage" }
                            p { "WireGate uses essential session cookies and authentication tokens to keep you signed in. It does not use analytics cookies, advertising pixels, or cross-site tracking." }
                        }
                        section {
                            h2 { "7. No Data Sharing" }
                            p { "WireGate does not share, sell, trade, or transmit your data to external parties. The application runs on your server, so data stays under your control." }
                        }
                        section {
                            h2 { "8. Open Source and Transparency" }
                            p { "WireGate is open source. You can inspect the source code to verify what is stored, which external communications exist, and how security is implemented." }
                        }
                        section {
                            h2 { "9. Contact and Support" }
                            p { "Refer to the project documentation or repository for questions. Because WireGate is self-hosted, your system administrator is responsible for your installation." }
                        }
                        section {
                            h2 { "10. Changes to This Policy" }
                            p { "This policy may be updated as WireGate changes. The date above indicates the latest revision; self-hosted operators decide when to update." }
                        }
                    }
                    footer { a href="/signin" { "Back to sign in" } span { "·" } a href="/" { "Dashboard" } }
                }
            }
        }
    }
}

const PRIVACY_CSS: &str = r#"
:root { color-scheme: dark light; --bg:#0c1017; --card:#111925; --text:#edf3fd; --muted:#9aabbf; --line:#253349; --accent:#6d98ff; }
* { box-sizing:border-box; }
body { margin:0; background:var(--bg); color:var(--text); font-family:ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif; line-height:1.75; }
.wrap { max-width:54rem; margin:0 auto; padding:2rem 1.25rem 4rem; }
nav { display:flex; justify-content:space-between; align-items:center; padding:1rem 0 2rem; }
.brand { color:var(--accent); font-weight:750; letter-spacing:.16em; text-transform:uppercase; text-decoration:none; }
.back { color:var(--muted); text-decoration:none; }
article { background:var(--card); border:1px solid var(--line); border-radius:1.5rem; padding:clamp(1.25rem,4vw,3rem); }
h1 { margin:0; font-size:clamp(2rem,5vw,3rem); }
.muted { color:var(--muted); margin-top:.35rem; }
h2 { margin:2.5rem 0 .75rem; font-size:1.4rem; }
h3 { margin:1.5rem 0 .5rem; font-size:1.1rem; }
p, li { color:color-mix(in srgb, var(--text) 88%, var(--muted)); }
ul { padding-left:1.35rem; }
footer { display:flex; gap:.75rem; justify-content:center; color:var(--muted); padding-top:2rem; font-size:.85rem; }
footer a { color:inherit; }
@media (prefers-color-scheme: light) {
  :root { --bg:#eef3fb; --card:#fff; --text:#111827; --muted:#5d6b80; --line:#dbe3ef; --accent:#3568e8; }
}
"#;

async fn robots(State(site): State<SiteState>) -> Response {
    for path in site.config.robots_paths() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            return text_response(content, "text/plain; charset=utf-8");
        }
    }
    text_response(
        "User-agent: *\nDisallow: /\n".to_string(),
        "text/plain; charset=utf-8",
    )
}

async fn favicon(State(site): State<SiteState>) -> Response {
    let candidates = [
        (site.config.dist_root.join("favicon.ico"), "image/x-icon"),
        (site.config.static_root.join("favicon.ico"), "image/x-icon"),
        (site.config.dist_root.join("favicon.png"), "image/png"),
        (site.config.static_root.join("favicon.png"), "image/png"),
    ];
    for (path, content_type) in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            return bytes_response(bytes, content_type);
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn dist_asset(State(site): State<SiteState>, AxumPath(path): AxumPath<String>) -> Response {
    let relative = format!("assets/{path}");
    if let Some(file) = resolve(&site.config.dist_root, &relative) {
        return file_response(file).await;
    }
    if let Some(file) = resolve(&site.config.static_root, &relative) {
        return file_response(file).await;
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn static_file(State(site): State<SiteState>, AxumPath(path): AxumPath<String>) -> Response {
    if unsafe_asset_path(&path) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(file) = resolve(&site.config.static_root, &path) {
        return file_response(file).await;
    }
    // The built bundle lives below `static/app/dist` in the Python image.
    if let Some(rest) = path.strip_prefix("app/dist/") {
        if let Some(file) = resolve(&site.config.dist_root, rest) {
            return file_response(file).await;
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

fn unsafe_asset_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let blocked = [
        "backup",
        "wgdashboard_backup",
        ".bak",
        ".backup",
        ".old",
        ".orig",
        ".tmp",
        ".swp",
        "~",
        ".git",
    ];
    if blocked.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    // Match the Python middleware: only the bundled assets directory may
    // serve JavaScript, never arbitrary uploaded files.
    lower.ends_with(".js") && !lower.contains("/assets/") && !lower.starts_with("assets/")
}

fn resolve(base: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.contains('\0') || relative.contains('\\') {
        return None;
    }
    let candidate = Path::new(relative);
    let mut resolved = base.to_path_buf();
    for component in candidate.components() {
        match component {
            Component::Normal(segment) => resolved.push(segment),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let canonical_base = base.canonicalize().ok()?;
    let canonical_file = resolved.canonicalize().ok()?;
    if !canonical_file.starts_with(&canonical_base) || !canonical_file.is_file() {
        return None;
    }
    Some(canonical_file)
}

async fn file_response(path: PathBuf) -> Response {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mime = mime_guess::from_ext(extension).first_or_octet_stream();
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mut response = bytes_response(bytes, mime.as_ref());
            let cache = if mime.as_ref().starts_with("text/html") {
                "no-cache, no-store, must-revalidate"
            } else {
                "public, max-age=3600"
            };
            if let Ok(value) = HeaderValue::from_str(cache) {
                response.headers_mut().insert(header::CACHE_CONTROL, value);
            }
            response
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to read static asset");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

fn bytes_response(bytes: Vec<u8>, content_type: &str) -> Response {
    let mut response = Response::new(Body::from(bytes));
    if let Ok(value) = HeaderValue::from_str(content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

fn text_response(body: String, content_type: &str) -> Response {
    let mut response = body.into_response();
    if let Ok(value) = HeaderValue::from_str(content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

fn html_response(
    body: String,
    status: StatusCode,
    nonce: &str,
    request_headers: &HeaderMap,
    noindex: bool,
) -> Response {
    let mut response = Html(body).into_response();
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(header::EXPIRES, HeaderValue::from_static("0"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "referrer-policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static(
            "accelerometer=(), autoplay=(), camera=(), display-capture=(), geolocation=(), microphone=(), payment=(), usb=()",
        ),
    );
    if noindex {
        headers.insert(
            "x-robots-tag",
            HeaderValue::from_static("noindex, nofollow, noarchive"),
        );
    }
    if request_is_secure(request_headers) {
        headers.insert(
            "strict-transport-security",
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    let csp = content_security_policy(nonce, request_headers);
    if let Ok(value) = HeaderValue::from_str(&csp) {
        headers.insert("content-security-policy", value);
    }
    response
}

fn request_is_secure(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').next().unwrap_or("").trim() == "https")
        .unwrap_or(false)
}

fn content_security_policy(nonce: &str, headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .filter(|value| {
            !value.is_empty()
                && value.chars().all(|character| {
                    character.is_ascii_alphanumeric() || ".-_[]:".contains(character)
                })
        })
        .unwrap_or_default();
    let (ws, wss) = if host.is_empty() {
        (String::new(), String::new())
    } else {
        (format!(" ws://{host}"), format!(" wss://{host}"))
    };
    let scripts = if nonce.is_empty() {
        "'self' 'wasm-unsafe-eval'".to_string()
    } else {
        format!("'nonce-{nonce}' 'strict-dynamic' 'wasm-unsafe-eval'")
    };
    let script_elem = if nonce.is_empty() {
        "'self' 'wasm-unsafe-eval'".to_string()
    } else {
        format!("'self' 'nonce-{nonce}' 'wasm-unsafe-eval'")
    };
    format!(
        "default-src 'none'; script-src {scripts}; script-src-elem {script_elem}; \
style-src 'self' 'unsafe-inline'; style-src-elem 'self' 'unsafe-inline'; style-src-attr 'unsafe-inline'; \
img-src 'self' data:; font-src 'self'; manifest-src 'self'; base-uri 'self'; form-action 'self'; \
connect-src 'self'{ws}{wss}; frame-src 'none'; frame-ancestors 'none'; object-src 'none'; \
worker-src 'self' blob:; child-src 'self' blob:; media-src 'self'"
    )
}

fn nonce() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn inject_nonce(html: &str, nonce: &str) -> String {
    if nonce.is_empty() || !html.contains("<script") {
        return html.to_string();
    }
    let Ok(pattern) = Regex::new(r"(?i)<script([^>]*)>") else {
        return html.to_string();
    };
    pattern
        .replace_all(html, |captures: &regex::Captures<'_>| {
            let attributes = captures.get(1).map(|value| value.as_str()).unwrap_or("");
            if attributes.to_ascii_lowercase().contains("nonce=") {
                captures[0].to_string()
            } else {
                format!("<script nonce=\"{nonce}\"{attributes}>")
            }
        })
        .into_owned()
}

fn built_in_index() -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "WireGate" }
                style {
                    "body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0c1017;color:#eef4ff;font-family:ui-sans-serif,system-ui,sans-serif}"
                    "main{max-width:38rem;padding:3rem;border:1px solid #27354a;border-radius:1.25rem;background:#141b26}"
                    "h1{margin-top:0}p{color:#9cacbf;line-height:1.65}a{color:#7ea3ff}"
                    "code{background:#0a0f16;padding:.15rem .4rem;border-radius:.35rem}"
                }
            }
            body {
                main {
                    h1 { "WireGate is running" }
                    p { "The API is available under " code { "/api" } ". The dashboard bundle has not been built yet; run the Dioxus web build and place it in the configured static directory." }
                    p { a href="/api/health" { "Check service health" } " · " a href="/privacy" { "Privacy policy" } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use tower::ServiceExt;
    use wiregate_api::Settings;

    async fn test_site() -> (tempfile::TempDir, Router) {
        let directory = tempfile::tempdir().unwrap();
        let settings = Settings::for_tests(directory.path().to_string_lossy().to_string());
        let state = AppState::in_memory(settings).await.unwrap();
        let dist = directory.path().join("static/app/dist");
        std::fs::create_dir_all(dist.join("assets")).unwrap();
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><html><head><script type=\"module\" src=\"/assets/app.js\"></script></head><body><div id=\"main\"></div></body></html>",
        )
        .unwrap();
        std::fs::write(dist.join("assets/app.js"), "console.log('wiregate');").unwrap();
        let config = SiteConfig {
            static_root: directory.path().join("static"),
            dist_root: dist,
        };
        (directory, build_router(state, config))
    }

    #[tokio::test]
    async fn spa_index_gets_a_csp_nonce() {
        let (_directory, router) = test_site().await;
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/configuration/wg0/peers")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let csp = response
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(csp.contains("'strict-dynamic'"));
        let body = String::from_utf8(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("<script nonce=\""));
        assert!(body.contains("src=\"/assets/app.js\""));
    }

    #[tokio::test]
    async fn assets_and_robots_are_served() {
        let (_directory, router) = test_site().await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/assets/app.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/javascript"
        );
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/robots.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = String::from_utf8(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("Disallow"));
    }

    #[tokio::test]
    async fn blocks_traversal_and_backup_assets() {
        let (_directory, router) = test_site().await;
        for path in [
            "/static/%2e%2e/secret",
            "/static/app/dist/backup.conf",
            "/static/app.js",
        ] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert!(
                response.status().is_client_error(),
                "{path} returned {}",
                response.status()
            );
        }
    }

    #[tokio::test]
    async fn public_pages_render_without_authentication() {
        let (_directory, router) = test_site().await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/share")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = String::from_utf8(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("expired or invalid"));
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/privacy")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn nonce_injection_is_idempotent() {
        let html = "<script src=a></script><script nonce=\"x\" src=b></script>";
        let once = inject_nonce(html, "abc");
        assert_eq!(once.matches("nonce=\"abc\"").count(), 1);
        assert_eq!(inject_nonce(&once, "abc"), once);
    }
}
