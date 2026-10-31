// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! HTTP API for WireGate.
//!
//! The router mirrors the FastAPI application: JSON envelopes, session
//! cookies, CSRF checks, API keys, SSE and WebSocket endpoints. It is mounted
//! under `/api` by the server binary.

pub mod auth;
pub mod dashboard_config;
pub mod error;
pub mod fernet;
pub mod ldap;
pub mod rate_limit;
pub mod routes;
pub mod session;
pub mod settings;
pub mod state;

use std::sync::Arc;

use axum::middleware;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::rate_limit::rate_limit_middleware;
use crate::routes::{
    auth as auth_routes, configurations, cps, dashboard, data_charts, database, email, events,
    health, hooks, jobs, ldap as ldap_routes, locale, mesh, metrics, peers, pools, snapshots, tor,
    traffic_weir, tunnels, utils,
};
use crate::session::{csrf_middleware, security_headers_middleware, session_middleware};
use crate::state::AppState;

pub use error::ApiError;
pub use settings::Settings;
pub use state::AppState as WireGateState;

pub fn build_router(state: Arc<AppState>) -> Router {
    let public = Router::new()
        .route("/handshake", get(auth_routes::handshake))
        .route("/security-check", get(auth_routes::security_check))
        .route(
            "/validateAuthentication",
            get(auth_routes::validate_authentication),
        )
        .route(
            "/requireAuthentication",
            get(auth_routes::require_authentication),
        )
        .route("/authenticate", post(auth_routes::authenticate))
        .route(
            "/signout",
            get(auth_routes::signout).post(auth_routes::signout),
        )
        .route("/csrf-token", get(auth_routes::csrf_token))
        .route("/isTotpEnabled", get(auth_routes::is_totp_enabled))
        .route("/Welcome_GetTotpLink", get(auth_routes::welcome_totp_link))
        .route(
            "/Welcome_VerifyTotpLink",
            post(auth_routes::welcome_verify_totp),
        )
        .route("/Reset_MFA", post(auth_routes::reset_mfa))
        .route("/Welcome_Finish", post(auth_routes::welcome_finish))
        .route("/rate-limit-status", get(auth_routes::rate_limit_status))
        .route("/reset-rate-limit", post(auth_routes::reset_rate_limit))
        .route("/validate-csrf", post(auth_routes::validate_csrf))
        .route(
            "/distributed-rate-limit-test",
            get(auth_routes::distributed_rate_limit_test),
        )
        .route("/rate-limit-metrics", get(auth_routes::rate_limit_metrics))
        .route("/rate-limit-health", get(auth_routes::rate_limit_health))
        .route(
            "/top-limited-identifiers",
            get(auth_routes::top_limited_identifiers),
        )
        .route(
            "/cleanup-rate-limit-metrics",
            post(auth_routes::cleanup_rate_limit_metrics),
        )
        .route("/getDashboardTheme", get(dashboard::get_dashboard_theme))
        .route(
            "/getDashboardVersion",
            get(dashboard::get_dashboard_version),
        )
        .route("/getDashboardProto", get(dashboard::get_dashboard_proto))
        .route("/health", get(health::health_check))
        .route("/locale", get(locale::get_locale))
        .route("/locale/available", get(locale::get_available_languages))
        .route("/sharePeer/get", get(peers::share_peer_get))
        .route("/ws/dashboard", get(events::dashboard))
        .route("/ws/live_stats", get(events::live_stats))
        .route("/ws/system_status", get(events::system_status));

    let protected = Router::new()
        .route(
            "/getConfigurations",
            get(configurations::get_configurations),
        )
        .route(
            "/refreshPublicKeys",
            post(configurations::refresh_public_keys),
        )
        .route(
            "/cleanupOrphanedConfigurations",
            post(configurations::cleanup_orphaned_configurations),
        )
        .route("/addConfiguration", post(configurations::add_configuration))
        .route(
            "/toggleConfiguration/",
            get(configurations::toggle_configuration),
        )
        .route(
            "/toggleConfiguration",
            get(configurations::toggle_configuration),
        )
        .route(
            "/updateConfiguration",
            post(configurations::update_configuration),
        )
        .route(
            "/getConfigurationRawFile",
            get(configurations::get_configuration_raw_file),
        )
        .route(
            "/updateConfigurationRawFile",
            post(configurations::update_configuration_raw_file),
        )
        .route(
            "/deleteConfiguration",
            post(configurations::delete_configuration),
        )
        .route(
            "/renameConfiguration",
            post(configurations::rename_configuration),
        )
        .route(
            "/getWireguardConfigurationInfo",
            get(configurations::get_configuration_info),
        )
        .route("/systemStatus", get(configurations::system_status))
        .route(
            "/config-status-stream",
            get(configurations::config_status_stream),
        )
        .route("/addPeers/{config_name}", post(peers::add_peers))
        .route(
            "/updatePeerSettings/{config_name}",
            post(peers::update_peer_settings),
        )
        .route("/resetPeerData/{config_name}", post(peers::reset_peer_data))
        .route("/deletePeers/{config_name}", post(peers::delete_peers))
        .route("/restrictPeers/{config_name}", post(peers::restrict_peers))
        .route(
            "/allowAccessPeers/{config_name}",
            post(peers::allow_access_peers),
        )
        .route("/downloadPeer/{config_name}", get(peers::download_peer))
        .route(
            "/downloadAllPeers/{config_name}",
            get(peers::download_all_peers),
        )
        .route(
            "/getAvailableIPs/{config_name}",
            get(peers::get_available_ips),
        )
        .route("/sharePeer/create", post(peers::share_peer_create))
        .route("/sharePeer/update", post(peers::share_peer_update))
        .route(
            "/getDashboardConfiguration",
            get(dashboard::get_dashboard_configuration),
        )
        .route(
            "/updateDashboardConfigurationItem",
            post(dashboard::update_dashboard_configuration_item),
        )
        .route(
            "/getDashboardAPIKeys",
            get(dashboard::get_dashboard_api_keys),
        )
        .route(
            "/newDashboardAPIKey",
            post(dashboard::new_dashboard_api_key),
        )
        .route(
            "/deleteDashboardAPIKey",
            post(dashboard::delete_dashboard_api_key),
        )
        .route(
            "/getConfigTablesPreUp",
            post(hooks::get_config_tables_preup),
        )
        .route(
            "/getConfigTablesPostUp",
            post(hooks::get_config_tables_postup),
        )
        .route(
            "/getConfigTablesPreDown",
            post(hooks::get_config_tables_predown),
        )
        .route(
            "/getConfigTablesPostDown",
            post(hooks::get_config_tables_postdown),
        )
        .route(
            "/updateConfigTablesPreUp",
            post(hooks::update_config_tables_preup),
        )
        .route(
            "/updateConfigTablesPostUp",
            post(hooks::update_config_tables_postup),
        )
        .route(
            "/updateConfigTablesPreDown",
            post(hooks::update_config_tables_predown),
        )
        .route(
            "/updateConfigTablesPostDown",
            post(hooks::update_config_tables_postdown),
        )
        // ----------------------------------------------------------------
        // Peer schedule jobs
        // ----------------------------------------------------------------
        .route("/savePeerScheduleJob/", post(jobs::save_peer_schedule_job))
        .route(
            "/deletePeerScheduleJob/",
            post(jobs::delete_peer_schedule_job),
        )
        .route(
            "/getPeerScheduleJobLogs/{config_name}",
            get(jobs::get_job_logs),
        )
        // ----------------------------------------------------------------
        // Snapshots / backups
        // ----------------------------------------------------------------
        .route(
            "/getConfigurationBackup",
            get(snapshots::get_configuration_backup),
        )
        .route(
            "/getAllConfigurationBackup",
            get(snapshots::get_all_configuration_backup),
        )
        .route(
            "/createConfigurationBackup",
            get(snapshots::create_configuration_backup),
        )
        .route(
            "/deleteConfigurationBackup",
            post(snapshots::delete_configuration_backup),
        )
        .route(
            "/restoreConfigurationBackup",
            post(snapshots::restore_configuration_backup),
        )
        .route(
            "/downloadConfigurationBackup",
            get(snapshots::download_configuration_backup),
        )
        .route(
            "/uploadConfigurationBackup",
            post(snapshots::upload_configuration_backup),
        )
        // ----------------------------------------------------------------
        // Tunnels
        // ----------------------------------------------------------------
        .route(
            "/wgtcptunnel/enable/{config_name}",
            post(tunnels::enable_wgtcptunnel),
        )
        .route(
            "/wgtcptunnel/disable/{config_name}",
            post(tunnels::disable_wgtcptunnel),
        )
        .route("/wgtcptunnel/status", get(tunnels::wgtcptunnel_status))
        .route("/wgtcptunnel/routes", get(tunnels::wgtcptunnel_routes))
        .route(
            "/cloudflare/tunnel/enable/{config_name}",
            post(tunnels::enable_cloudflare_tunnel),
        )
        .route(
            "/cloudflare/tunnel/disable/{config_name}",
            post(tunnels::disable_cloudflare_tunnel),
        )
        .route("/cloudflare/tunnel/status", get(tunnels::cloudflare_status))
        .route(
            "/cloudflare/settings",
            get(tunnels::get_cloudflare_settings).post(tunnels::save_cloudflare_settings),
        )
        .route("/cloudflare/verify", post(tunnels::verify_cloudflare))
        // ----------------------------------------------------------------
        // Tor
        // ----------------------------------------------------------------
        .route("/tor/config", get(tor::get_tor_config))
        .route("/tor/plugins", get(tor::get_tor_plugins))
        .route("/tor/config/update", post(tor::update_tor_config))
        .route("/tor/plugin/update", post(tor::update_tor_plugin))
        .route("/tor/bridges/refresh", post(tor::refresh_tor_bridges))
        .route("/tor/process/control", post(tor::control_tor_process))
        .route("/tor/process/status", get(tor::tor_process_status))
        .route("/tor/logs/files", get(tor::get_tor_log_files))
        .route("/tor/logs", get(tor::get_tor_logs))
        .route("/tor/logs/clear", post(tor::clear_tor_logs))
        // ----------------------------------------------------------------
        // Traffic weir
        // ----------------------------------------------------------------
        .route(
            "/set_peer_rate_limit",
            post(traffic_weir::set_peer_rate_limit),
        )
        .route(
            "/set_peer_rate_limits_batch",
            post(traffic_weir::set_peer_rate_limits_batch),
        )
        .route(
            "/remove_peer_rate_limits_batch",
            post(traffic_weir::remove_peer_rate_limits_batch),
        )
        .route(
            "/get_peer_rate_limit",
            get(traffic_weir::get_peer_rate_limit),
        )
        .route(
            "/remove_peer_rate_limit",
            post(traffic_weir::remove_peer_rate_limit),
        )
        .route(
            "/get_interface_scheduler",
            get(traffic_weir::get_interface_scheduler),
        )
        .route("/nuke_interface", post(traffic_weir::nuke_interface))
        // ----------------------------------------------------------------
        // CPS patterns / adaptation
        // ----------------------------------------------------------------
        .route("/cps-patterns/statistics", get(cps::cps_statistics))
        .route("/cps-patterns/{protocol}", get(cps::cps_random))
        .route("/cps-patterns/{protocol}/all", get(cps::cps_all))
        .route("/cps-patterns", post(cps::add_cps_pattern))
        // Same segment wildcard as the GET above; Axum merges method routers
        // per path, but both registrations must use the same parameter name.
        .route("/cps-patterns/{protocol}", delete(cps::delete_cps_pattern))
        .route(
            "/cps/adaptation/stats/{config_name}",
            get(cps::adaptation_stats),
        )
        .route(
            "/cps/adaptation/trigger/{config_name}",
            post(cps::trigger_adaptation),
        )
        .route(
            "/cps/adaptation/patterns/{config_name}",
            get(cps::best_patterns),
        )
        // ----------------------------------------------------------------
        // Mesh
        // ----------------------------------------------------------------
        .route("/mesh/list", get(mesh::list_meshes))
        .route("/mesh/configurations", get(mesh::mesh_configurations))
        .route("/mesh/create", post(mesh::create_mesh))
        .route("/mesh/upload", post(mesh::upload_external))
        .route(
            "/mesh/{mesh_id}",
            get(mesh::get_mesh).delete(mesh::delete_mesh),
        )
        .route(
            "/mesh/{mesh_id}/connection",
            post(mesh::add_connection).delete(mesh::remove_connection),
        )
        .route(
            "/mesh/{mesh_id}/connections/bulk",
            post(mesh::update_connections_bulk),
        )
        .route("/mesh/{mesh_id}/upload", post(mesh::add_external_to_mesh))
        .route("/mesh/{mesh_id}/node", post(mesh::add_node))
        .route("/mesh/{mesh_id}/node/{node_id}", delete(mesh::remove_node))
        .route("/mesh/{mesh_id}/preview", get(mesh::preview_mesh))
        .route("/mesh/{mesh_id}/apply", post(mesh::apply_mesh))
        .route(
            "/mesh/{mesh_id}/check-collisions",
            get(mesh::check_collisions),
        )
        .route("/mesh/{mesh_id}/suggest-ip", get(mesh::suggest_mesh_ip))
        // ----------------------------------------------------------------
        // Metrics
        // ----------------------------------------------------------------
        .route("/metrics", get(metrics::get_metrics))
        .route("/metrics/tasks", get(metrics::get_task_metrics))
        .route("/metrics/database", get(metrics::get_database_metrics))
        .route("/metrics/cleanup", post(metrics::cleanup_metrics))
        // ----------------------------------------------------------------
        // Database configuration
        // ----------------------------------------------------------------
        .route(
            "/database/config",
            get(database::get_database_config).post(database::update_database_config),
        )
        .route("/database/stats", get(database::get_database_stats))
        .route("/database/test", post(database::test_database_connections))
        .route(
            "/database/clear-cache",
            post(database::clear_database_cache),
        )
        // ----------------------------------------------------------------
        // Utilities, locale, email, charts, pools
        // ----------------------------------------------------------------
        .route(
            "/ping/getAllPeersIpAddress",
            get(utils::get_all_peers_ip_address),
        )
        .route("/ping/execute", get(utils::execute_ping))
        .route("/traceroute/execute", get(utils::execute_traceroute))
        .route(
            "/getCurrentVersionChangelog",
            get(utils::get_current_version_changelog),
        )
        .route("/getDashboardUpdate", get(utils::get_dashboard_update))
        .route("/locale/update", post(locale::update_locale))
        .route("/email/ready", get(email::email_ready))
        .route("/email/send", post(email::email_send))
        .route("/email/previewBody", post(email::email_preview_body))
        // ----------------------------------------------------------------
        // LDAP
        // ----------------------------------------------------------------
        .route("/getLDAPSettings", get(ldap_routes::get_ldap_settings))
        .route("/saveLDAPSettings", post(ldap_routes::save_ldap_settings))
        .route(
            "/testLDAPConnection",
            post(ldap_routes::test_ldap_connection),
        )
        .route(
            "/getConfigurationRealtimeTraffic",
            get(data_charts::get_configuration_realtime_traffic),
        )
        .route("/threadPool/status", get(pools::thread_pool_status))
        .route("/threadPool/bulkPeerStatus", post(pools::bulk_peer_status))
        .route("/threadPool/bulkRedisOps", post(pools::bulk_redis_ops))
        .route("/threadPool/bulkFileOps", post(pools::bulk_file_ops))
        .route("/threadPool/bulkWgCommands", post(pools::bulk_wg_commands))
        .route("/processPool/status", get(pools::process_pool_status))
        .route(
            "/processPool/bulkPeerProcessing",
            post(pools::bulk_peer_processing),
        )
        .route(
            "/processPool/bulkPeerValidation",
            post(pools::bulk_peer_validation),
        )
        .route(
            "/processPool/bulkPeerEncryption",
            post(pools::bulk_peer_encryption),
        )
        .route(
            "/processPool/bulkUsageAnalysis",
            post(pools::bulk_usage_analysis),
        )
        .route(
            "/processPool/bulkQrGeneration",
            post(pools::bulk_qr_generation),
        )
        .route(
            "/processPool/performanceTest",
            post(pools::process_pool_performance_test),
        );

    let api = public
        .merge(protected)
        .fallback(|| async {
            (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({
                    "status": false,
                    "message": "Not found",
                    "data": null,
                    "error": "Not found",
                })),
            )
        })
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            csrf_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            session_middleware,
        ))
        .layer(middleware::from_fn(security_headers_middleware))
        // Outermost API layer: count every request, including ones that later
        // fail authentication or CSRF validation.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_middleware,
        ));

    Router::new().nest("/api", api).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use serde_json::Value;
    use tower::ServiceExt;

    async fn test_app() -> (tempfile::TempDir, Router) {
        let directory = tempfile::tempdir().unwrap();
        let settings = Settings::for_tests(directory.path().to_string_lossy().to_string());
        let state = AppState::in_memory(settings).await.unwrap();
        let router = build_router(state);
        (directory, router)
    }

    async fn json_body(response: axum::response::Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn public_metadata_routes_match_envelope() {
        let (_directory, router) = test_app().await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/getDashboardVersion")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        let body = json_body(response).await;
        assert_eq!(body["status"], true);
        assert_eq!(body["data"], Settings::load().dashboard_version);

        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/handshake")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["status"], true);

        // The browser client fetches a CSRF token before signing in, so this
        // route must work without an authenticated session.
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/csrf-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        assert_eq!(body["status"], true);
        assert!(body["data"]["csrf_token"]
            .as_str()
            .is_some_and(|token| !token.is_empty()));
    }

    #[tokio::test]
    async fn unknown_route_uses_standard_envelope() {
        let (_directory, router) = test_app().await;
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(json_body(response).await["status"], false);
    }

    /// `Router::nest` strips `/api` before inner layers run, so a path check on
    /// `request.uri()` silently disabled the limiter outside `TESTING_MODE`.
    #[tokio::test]
    async fn rate_limit_counts_requests_inside_nested_api_router() {
        let directory = tempfile::tempdir().unwrap();
        let mut settings = Settings::for_tests(directory.path().to_string_lossy().to_string());
        settings.testing_mode = false;
        let state = AppState::in_memory(settings).await.unwrap();
        let router = build_router(state);

        let mut last_status = StatusCode::OK;
        for _ in 0..11 {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/authenticate")
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"username":"attacker","password":"wrong"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            last_status = response.status();
        }

        assert_eq!(
            last_status,
            StatusCode::TOO_MANY_REQUESTS,
            "11th unauthenticated request must be rate limited"
        );
    }
}
