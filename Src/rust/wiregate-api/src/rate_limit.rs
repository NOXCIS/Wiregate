// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Per-client rate limiting for the API surface.
//!
//! The limiter is intentionally process-local: simple mode has no Redis, and a
//! single WireGate process is the common deployment. Scale-mode nodes enforce
//! their own windows; the compatibility status/metrics endpoints keep the same
//! response shape as the V2 dashboard.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, OriginalUri, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::AppState;

/// Autowindow for failed/successful login attempts. Kept at the V2 contract of
/// ten attempts per five minutes; successful requests count too, so a client
/// cannot hammer the endpoint between logins.
const AUTH_WINDOW_SECS: i64 = 300;
const AUTH_MIN_LIMIT: i64 = 10;

/// Client address resolved for this request. Inserted by the middleware so
/// handlers (brute-force lockout, status) use the same identifier as the
/// limiter rather than re-parsing proxy headers inconsistently.
#[derive(Debug, Clone)]
pub struct ClientIp(pub String);

fn forwarded_ip(request: &Request) -> Option<String> {
    request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn peer_ip(request: &Request) -> Option<IpAddr> {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip())
}

fn resolved_ip(request: &Request) -> String {
    if let Some(forwarded) = forwarded_ip(request) {
        return forwarded;
    }
    peer_ip(request)
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn is_api(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// Full request path as routed from the root router.
///
/// `Router::nest` strips the mount prefix (`/api`) from `request.uri()` before
/// the nested router's layers run. Without `OriginalUri` every API request
/// would look like `/authenticate`, fail [`is_api`], and silently bypass the
/// limiter in production (`TESTING_MODE=false`).
fn request_path(request: &Request) -> String {
    request
        .extensions()
        .get::<OriginalUri>()
        .map(|OriginalUri(uri)| uri.path().to_string())
        .unwrap_or_else(|| request.uri().path().to_string())
}

fn is_auth(path: &str) -> bool {
    path.ends_with("/authenticate")
}

/// Enforce the API window for this request and attach [`ClientIp`].
pub async fn rate_limit_middleware(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request_path(&request);
    let identifier = resolved_ip(&request);
    let peer_is_loopback = peer_ip(&request)
        .map(|ip| ip.is_loopback())
        .unwrap_or(false);
    request
        .extensions_mut()
        .insert(ClientIp(identifier.clone()));

    if !is_api(&path) || state.settings.testing_mode || peer_is_loopback {
        return next.run(request).await;
    }

    let (limit, window) = if is_auth(&path) {
        (
            state.settings.auth_rate_limit.max(AUTH_MIN_LIMIT),
            AUTH_WINDOW_SECS,
        )
    } else {
        (
            state.settings.api_rate_limit.max(1),
            state.settings.rate_limit_window.max(1),
        )
    };

    let info = state.auth.hit_rate_limit(&identifier, limit, window);
    if info.limited {
        let retry_after = (info.reset_time - chrono::Utc::now().timestamp()).max(1);
        return ApiError::Http {
            status: axum::http::StatusCode::TOO_MANY_REQUESTS,
            message: "Rate limit exceeded. Please try again later.".to_string(),
            data: Some(serde_json::json!({
                "retry_after": retry_after,
                "limit": info.limit,
                "window": info.window,
                "current_requests": info.current_requests,
                "identifier": identifier,
            })),
        }
        .into_response();
    }

    next.run(request).await
}
