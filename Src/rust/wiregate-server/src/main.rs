// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! `wiregate-server` entrypoint.
//!
//! Startup order: settings, bootstrap, TLS
//! discovery/generation, background workers, then the HTTPS listener. A
//! `--no-tls` development mode is available, but production defaults to TLS
//! exactly like the Python server.

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::extract::DefaultBodyLimit;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use axum_server::Handle;
use clap::Parser;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;
use tracing_subscriber::EnvFilter;
use wiregate_api::state::AppState;
use wiregate_api::Settings;
use wiregate_server::{site, tasks, tls};

#[derive(Debug, Parser)]
#[command(
    name = "wiregate-server",
    version,
    about = "WireGate dashboard and API server"
)]
struct Args {
    /// Bind address. Defaults to the dashboard `Server/app_ip` setting.
    #[arg(long, env = "WGD_APP_HOST")]
    host: Option<String>,
    /// HTTPS port. Defaults to `WGD_REMOTE_ENDPOINT_PORT` or the dashboard setting.
    #[arg(long, env = "WGD_REMOTE_ENDPOINT_PORT")]
    port: Option<u16>,
    /// TLS certificate (PEM). Overrides `SSL_CERTFILE` and discovery.
    #[arg(long)]
    certfile: Option<PathBuf>,
    /// TLS private key (PEM). Overrides `SSL_KEYFILE` and discovery.
    #[arg(long)]
    keyfile: Option<PathBuf>,
    /// Disable TLS for local development.
    #[arg(long, alias = "http", env = "WIREGATE_DISABLE_TLS")]
    no_tls: bool,
    /// Directory containing the built Dioxus SPA (`index.html`, `assets/`).
    #[arg(long, env = "WIREGATE_DIST_DIR")]
    dist_dir: Option<PathBuf>,
    /// Directory mounted at `/static` (the Python layout uses `./static`).
    #[arg(long, env = "WIREGATE_STATIC_ROOT")]
    static_dir: Option<PathBuf>,
    /// Log level (overrides `UVICORN_LOG_LEVEL`).
    #[arg(long)]
    loglevel: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    init_tracing(args.loglevel.as_deref());

    // axum-server builds a rustls config itself; install the ring provider
    // once before any TLS configuration is constructed.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let settings = Settings::load();
    let state = AppState::new(settings.clone())
        .await
        .context("failed to initialise application state")?;

    let host = args
        .host
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            let configured = state.dashboard.get_string("Server", "app_ip");
            (!configured.trim().is_empty()).then_some(configured)
        })
        .unwrap_or_else(|| "0.0.0.0".to_string());
    let port = args
        .port
        .or_else(|| {
            state
                .dashboard
                .get_string("Server", "app_port")
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or(6060);
    let address: SocketAddr = format!("{host}:{port}")
        .parse()
        .with_context(|| format!("invalid listen address {host}:{port}"))?;

    let mut site_config = site::SiteConfig::discover(args.dist_dir.clone());
    if let Some(static_dir) = args.static_dir.clone() {
        site_config.static_root = static_dir;
    }

    let api = wiregate_api::build_router(state.clone());
    let assets = site::build_router(state.clone(), site_config.clone());
    let merged = api
        .merge(assets)
        .layer(DefaultBodyLimit::max(settings.max_request_size))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::DEBUG)),
        );
    let app = with_prefix(merged, &settings.wgd_app_prefix);

    let background = tasks::spawn_background_tasks(state.clone());
    let cancellation = background.cancellation();
    let handle = Handle::new();
    let shutdown_handle = handle.clone();
    let signal_cancellation = cancellation.clone();
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received; draining connections");
        signal_cancellation.cancel();
        shutdown_handle.graceful_shutdown(Some(Duration::from_secs(5)));
    });

    let result = if args.no_tls {
        tracing::warn!(
            address = %address,
            "TLS disabled (--no-tls); use this only for local development"
        );
        axum_server::bind(address)
            .handle(handle)
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .context("HTTP server failed")
    } else {
        let env_cert = env_path("SSL_CERTFILE");
        let env_key = env_path("SSL_KEYFILE");
        let certificates = tls::ensure_certificates(
            args.certfile.as_deref(),
            args.keyfile.as_deref(),
            env_cert.as_deref(),
            env_key.as_deref(),
        )
        .context("failed to locate or generate TLS certificates")?;
        if certificates.generated {
            tracing::warn!(
                cert = %certificates.cert.display(),
                key = %certificates.key.display(),
                "using an auto-generated self-signed certificate"
            );
        }
        tracing::info!(
            address = %address,
            cert = %certificates.cert.display(),
            "WireGate listening with TLS"
        );
        let tls_config = RustlsConfig::from_pem_file(&certificates.cert, &certificates.key)
            .await
            .with_context(|| {
                format!(
                    "failed to load certificate {} and key {}",
                    certificates.cert.display(),
                    certificates.key.display()
                )
            })?;
        axum_server::bind_rustls(address, tls_config)
            .handle(handle)
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .context("HTTPS server failed")
    };

    // The signal task also cancels workers; cancel again so an early server
    // error still stops the loops deterministically.
    cancellation.cancel();
    background.shutdown().await;
    tasks::shutdown_supervisors(state.as_ref()).await;
    tracing::info!("WireGate stopped");
    result
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn with_prefix(app: Router, prefix: &str) -> Router {
    let prefix = prefix.trim().trim_end_matches('/');
    if prefix.is_empty() || prefix == "/" {
        return app;
    }
    let prefix = if prefix.starts_with('/') {
        prefix.to_string()
    } else {
        format!("/{prefix}")
    };
    Router::new().nest(&prefix, app)
}

fn init_tracing(loglevel: Option<&str>) {
    let level = loglevel
        .map(ToString::to_string)
        .or_else(|| env::var("UVICORN_LOG_LEVEL").ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "info".to_string());
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(&level))
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_thread_ids(false)
        .try_init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(%error, "failed to listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(unix)]
    let quit = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::quit()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to listen for SIGQUIT");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    #[cfg(not(unix))]
    let quit = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
        _ = quit => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_are_normalised() {
        let app = Router::new();
        let _ = with_prefix(app.clone(), "");
        let _ = with_prefix(app.clone(), "/");
        let _ = with_prefix(app.clone(), "wiregate");
        let _ = with_prefix(app, "/wiregate/");
    }
}
