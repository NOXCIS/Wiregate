// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Shared application state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use wiregate_domain::model::PeerDefaults;
use wiregate_domain::registry::ConfigRegistry;
use wiregate_domain::Configuration;
use wiregate_store::Store;
use wiregate_system::metrics::MetricsCollector;
use wiregate_system::{CommandRunner, HookKind, HookStore, WgBackend, WgVariant};

use crate::auth::AuthService;
use crate::dashboard_config::DashboardConfig;
use crate::session::{load_or_create_secret, SessionCipher};
use crate::settings::Settings;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("failed to open database: {0}")]
    Database(#[from] wiregate_store::StoreError),
    #[error("failed to load dashboard configuration: {0}")]
    Config(#[from] crate::dashboard_config::ConfigError),
    #[error("failed to load configuration {name}: {error}")]
    Configuration { name: String, error: String },
}

pub struct AppState {
    pub settings: Settings,
    pub store: Arc<Store>,
    pub dashboard: Arc<DashboardConfig>,
    pub auth: Arc<AuthService>,
    pub configs: RwLock<ConfigRegistry>,
    /// Incremented whenever the in-memory registry is mutated. `reload`
    /// snapshots it before reading the config directory and refuses to swap in
    /// a registry built from a stale view: a watcher reload racing an API
    /// update used to clobber the fresh copy (lost PreUp/hook paths and the
    /// like under concurrent load).
    pub config_epoch: AtomicU64,
    /// Serializes configuration creation so the duplicate-name/port/address
    /// probe (read lock) and the insert (write lock) cannot interleave between
    /// concurrent requests (TOCTOU).
    pub create_lock: tokio::sync::Mutex<()>,
    pub wg: WgBackend,
    pub hooks: HookStore,
    pub weir: wiregate_system::TrafficWeirController,
    pub metrics: std::sync::Mutex<MetricsCollector>,
    pub telemetry: wiregate_system::telemetry::SystemMetrics,
    pub traffic_monitor: tokio::sync::Mutex<wiregate_system::TrafficRateMonitor>,
    pub meshes: tokio::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>,
    pub background_tasks: RwLock<std::collections::HashMap<String, serde_json::Value>>,
    pub sessions: SessionCipher,
    pub tunnels:
        tokio::sync::Mutex<std::collections::HashMap<String, wiregate_system::TunnelSupervisor>>,
    pub cloudflare:
        tokio::sync::Mutex<std::collections::HashMap<String, wiregate_system::TunnelSupervisor>>,
    pub tor:
        tokio::sync::Mutex<std::collections::HashMap<String, wiregate_system::TunnelSupervisor>>,
    pub started_at: Instant,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppState")
            .field("settings", &self.settings)
            .field(
                "configs",
                &self.configs.read().map(|registry| registry.len()),
            )
            .finish()
    }
}

impl AppState {
    pub async fn new(settings: Settings) -> Result<Arc<Self>, StateError> {
        let store = Arc::new(Self::open_store(&settings).await?);
        let dashboard = Arc::new(DashboardConfig::load(settings.clone())?);
        let auth = Arc::new(AuthService::new(settings.clone(), store.clone()));
        auth.initialize().await;

        let secret = load_or_create_secret(&settings);
        let sessions = SessionCipher::new(&secret, settings.session_timeout());

        let conf_path = PathBuf::from(dashboard.get_string("Server", "wg_conf_path"));
        let runner = CommandRunner::new();
        let wg = WgBackend::new(runner.clone(), conf_path);
        let hook_root = PathBuf::from(dashboard.get_string("Server", "iptable_rules_path"));
        let hooks = HookStore::new(hook_root, runner.clone());
        let weir = wiregate_system::TrafficWeirController::default_binary(runner);

        let state = Arc::new(Self {
            settings: settings.clone(),
            store,
            dashboard,
            auth,
            configs: RwLock::new(ConfigRegistry::new()),
            config_epoch: AtomicU64::new(0),
            create_lock: tokio::sync::Mutex::new(()),
            wg,
            hooks,
            weir,
            metrics: std::sync::Mutex::new(MetricsCollector::new()),
            telemetry: wiregate_system::telemetry::SystemMetrics::new(),
            traffic_monitor: tokio::sync::Mutex::new(wiregate_system::TrafficRateMonitor::new()),
            meshes: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            background_tasks: RwLock::new(std::collections::HashMap::new()),
            sessions,
            tunnels: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            cloudflare: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            tor: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            started_at: Instant::now(),
        });
        state.reload_configurations().await;
        Ok(state)
    }

    pub async fn in_memory(settings: Settings) -> Result<Arc<Self>, StateError> {
        let store = Arc::new(
            Store::connect_sqlite_memory()
                .await
                .map_err(StateError::Database)?,
        );
        let dashboard = Arc::new(DashboardConfig::from_path(
            settings.dashboard_conf.clone(),
            settings.clone(),
        )?);
        let auth = Arc::new(AuthService::new(settings.clone(), store.clone()));
        auth.initialize().await;
        let secret = load_or_create_secret(&settings);
        let sessions = SessionCipher::new(&secret, settings.session_timeout());
        let conf_path = PathBuf::from(dashboard.get_string("Server", "wg_conf_path"));
        let runner = CommandRunner::new();
        let wg = WgBackend::new(runner.clone(), conf_path);
        let hook_root = PathBuf::from(dashboard.get_string("Server", "iptable_rules_path"));
        let hooks = HookStore::new(hook_root, runner.clone());
        let weir = wiregate_system::TrafficWeirController::default_binary(runner);
        let state = Arc::new(Self {
            settings,
            store,
            dashboard,
            auth,
            configs: RwLock::new(ConfigRegistry::new()),
            config_epoch: AtomicU64::new(0),
            create_lock: tokio::sync::Mutex::new(()),
            wg,
            hooks,
            weir,
            metrics: std::sync::Mutex::new(MetricsCollector::new()),
            telemetry: wiregate_system::telemetry::SystemMetrics::new(),
            traffic_monitor: tokio::sync::Mutex::new(wiregate_system::TrafficRateMonitor::new()),
            meshes: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            background_tasks: RwLock::new(std::collections::HashMap::new()),
            sessions,
            tunnels: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            cloudflare: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            tor: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            started_at: Instant::now(),
        });
        state.reload_configurations().await;
        Ok(state)
    }

    async fn open_store(settings: &Settings) -> Result<Store, StateError> {
        let url = if settings.dashboard_type.eq_ignore_ascii_case("scale") {
            format!(
                "postgres://{}:{}@{}:{}/{}?sslmode={}",
                settings.postgres_user,
                settings.postgres_password,
                settings.postgres_host,
                settings.postgres_port,
                settings.postgres_db,
                settings.postgres_ssl_mode,
            )
        } else {
            format!(
                "sqlite://{}?mode=rwc",
                settings.db_path.join("wiregate.db").display()
            )
        };
        Store::connect(&wiregate_store::StoreConfig {
            url,
            max_connections: 20,
            min_connections: 1,
        })
        .await
        .map_err(StateError::Database)
    }

    pub fn peer_defaults(&self) -> PeerDefaults {
        PeerDefaults {
            dns: self.dashboard.get_string("Peers", "peer_global_dns"),
            endpoint_allowed_ip: self
                .dashboard
                .get_string("Peers", "peer_endpoint_allowed_ip"),
            mtu: self
                .dashboard
                .get_string("Peers", "peer_mtu")
                .parse()
                .unwrap_or(1420),
            keepalive: self
                .dashboard
                .get_string("Peers", "peer_keep_alive")
                .parse()
                .unwrap_or(0),
            remote_endpoint: self.dashboard.get_string("Peers", "remote_endpoint"),
        }
    }

    pub fn conf_dir(&self) -> PathBuf {
        PathBuf::from(self.dashboard.get_string("Server", "wg_conf_path"))
    }

    pub fn variant_for(&self, name: &str) -> WgVariant {
        self.configs
            .read()
            .ok()
            .and_then(|registry| registry.get(name).map(Configuration::protocol))
            .map(|protocol| match protocol {
                wiregate_domain::config_file::Protocol::AmneziaWg => WgVariant::Awg,
                wiregate_domain::config_file::Protocol::WireGuard => WgVariant::Wg,
            })
            .unwrap_or(WgVariant::Wg)
    }

    pub async fn reload_configurations(&self) {
        // Keep the previous in-memory copies so a transient read failure (for
        // example a config file rewritten root-owned by `wg-quick save`) does
        // not silently drop a live configuration from the registry.
        let previous: HashMap<String, Configuration> = self
            .configs
            .read()
            .map(|registry| {
                registry
                    .list()
                    .into_iter()
                    .map(|config| (config.name.clone(), config.clone()))
                    .collect()
            })
            .unwrap_or_default();

        // Reading + hydrating every configuration can take seconds on a busy
        // host. If an API mutation stores a newer copy while we work, swapping
        // our older snapshot in would silently lose it (this is what dropped
        // freshly written PreUp/PostUp hook paths during the parallel hammer).
        // Retry a few times; if mutations never stop, keep the live registry —
        // the config watcher will reload again on the next file change.
        for attempt in 0..3 {
            let epoch = self.config_epoch.load(Ordering::SeqCst);
            let registry = self.load_registry_from_disk(&previous).await;
            if let Ok(mut guard) = self.configs.write() {
                if self.config_epoch.load(Ordering::SeqCst) == epoch {
                    *guard = registry;
                    return;
                }
            }
            tracing::debug!(
                attempt,
                "configuration registry changed during reload; retrying"
            );
        }
        tracing::warn!("configuration registry not replaced: mutations kept landing during reload");
    }

    async fn load_registry_from_disk(
        &self,
        previous: &HashMap<String, Configuration>,
    ) -> ConfigRegistry {
        let directory = self.conf_dir();
        let defaults = self.peer_defaults();
        let mut registry = ConfigRegistry::new();
        if let Ok(entries) = std::fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|extension| extension.to_str()) != Some("conf") {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                    continue;
                };
                // Make sure the per-configuration peer tables exist before the
                // hydrating repository runs. Files provisioned by the shell
                // entrypoint have never been through the API, so their tables
                // may be missing on a fresh installation.
                let _ = self.store.ensure_config_schema(name).await;
                match Configuration::from_file(name, path.clone(), &defaults) {
                    Ok(mut config) => {
                        // The `.conf` file does not contain peer private keys or
                        // traffic counters; those live in the per-configuration
                        // database tables. Merge them back after re-reading the
                        // file so a file-watcher reload cannot wipe secrets.
                        self.hydrate_peer_state(&mut config).await;
                        config.status = self.wg.interface_up(name).await;
                        let _ = registry.insert(config);
                    }
                    Err(_) => {
                        // The entry can legitimately disappear (manual delete,
                        // snapshot restore); never resurrect a file-less one.
                        if !path.exists() {
                            tracing::debug!(
                                configuration = name,
                                "configuration file removed during reload"
                            );
                            continue;
                        }
                        // `wg-quick up/down` runs as root and may leave the file
                        // mode 0600 root-owned; repair it and retry once before
                        // deciding the configuration is really unreadable.
                        let _ = self.wg.fix_config_permissions(name).await;
                        match Configuration::from_file(name, path.clone(), &defaults) {
                            Ok(mut config) => {
                                self.hydrate_peer_state(&mut config).await;
                                config.status = self.wg.interface_up(name).await;
                                let _ = registry.insert(config);
                            }
                            Err(error) => {
                                if let Some(existing) = previous.get(name) {
                                    tracing::warn!(
                                        configuration = name,
                                        %error,
                                        "failed to reload configuration; keeping previous copy"
                                    );
                                    let _ = registry.insert(existing.clone());
                                } else {
                                    tracing::warn!(
                                        configuration = name,
                                        %error,
                                        "failed to load configuration"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        registry
    }

    async fn hydrate_peer_state(&self, config: &mut Configuration) {
        let repository = wiregate_store::PeerRepository::new(&self.store, &config.name);
        let Ok(stored) = repository.list().await else {
            return;
        };
        if let Ok(restricted) = repository.list_restricted().await {
            config.restricted_peers = restricted;
        }
        let by_id = stored
            .into_iter()
            .map(|peer| (peer.id.clone(), peer))
            .collect::<std::collections::HashMap<_, _>>();
        for peer in config.peers.iter_mut() {
            let Some(saved) = by_id.get(&peer.id) else {
                continue;
            };
            if !saved.private_key.is_empty() {
                peer.private_key = saved.private_key.clone();
            }
            if !saved.preshared_key.is_empty() {
                peer.preshared_key = saved.preshared_key.clone();
            }
            if !saved.name.is_empty() {
                peer.name = saved.name.clone();
            }
            if !saved.dns.is_empty() {
                peer.dns = saved.dns.clone();
            }
            if !saved.endpoint_allowed_ip.is_empty() {
                peer.endpoint_allowed_ip = saved.endpoint_allowed_ip.clone();
            }
            if saved.mtu > 0 {
                peer.mtu = saved.mtu;
            }
            if saved.keepalive > 0 {
                peer.keepalive = saved.keepalive;
            }
            if !saved.remote_endpoint.is_empty() {
                peer.remote_endpoint = saved.remote_endpoint.clone();
            }
            for (target, source) in [
                (&mut peer.i1, &saved.i1),
                (&mut peer.i2, &saved.i2),
                (&mut peer.i3, &saved.i3),
                (&mut peer.i4, &saved.i4),
                (&mut peer.i5, &saved.i5),
            ] {
                if !source.is_empty() {
                    *target = source.clone();
                }
            }
            if saved.wgtcptunnel_enabled {
                peer.wgtcptunnel_enabled = true;
            }
            peer.total_receive = saved.total_receive;
            peer.total_sent = saved.total_sent;
            peer.total_data = saved.total_data;
            peer.cumu_receive = saved.cumu_receive;
            peer.cumu_sent = saved.cumu_sent;
            peer.cumu_data = saved.cumu_data;
            peer.endpoint = saved.endpoint.clone();
            peer.latest_handshake = saved.latest_handshake.clone();
            peer.upload_rate_limit = saved.upload_rate_limit;
            peer.download_rate_limit = saved.download_rate_limit;
            peer.scheduler_type = saved.scheduler_type.clone();
            peer.traffic = saved.traffic.clone();
            peer.address_v4 = saved.address_v4.clone();
            peer.address_v6 = saved.address_v6.clone();
        }
    }

    pub fn configuration(&self, name: &str) -> Option<Configuration> {
        self.configs
            .read()
            .ok()
            .and_then(|registry| registry.get(name).cloned())
    }

    pub fn configuration_names(&self) -> Vec<String> {
        self.configs
            .read()
            .map(|registry| registry.names())
            .unwrap_or_default()
    }

    pub fn store_configuration(&self, config: Configuration) {
        if let Ok(mut registry) = self.configs.write() {
            let _ = registry.upsert(config);
            // Bump while still holding the write lock so a concurrent reload
            // cannot pass its epoch check between the insert and the bump.
            self.config_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn remove_configuration(&self, name: &str) -> Option<Configuration> {
        let Ok(mut registry) = self.configs.write() else {
            return None;
        };
        let removed = registry.remove(name);
        if removed.is_some() {
            // Same rule as store_configuration: bump under the write lock.
            self.config_epoch.fetch_add(1, Ordering::SeqCst);
        }
        removed
    }

    pub fn hook_path(&self, name: &str, kind: HookKind) -> PathBuf {
        self.hooks.script_path(name, kind)
    }

    pub fn set_task_status(&self, name: &str, status: serde_json::Value) {
        if let Ok(mut tasks) = self.background_tasks.write() {
            tasks.insert(name.to_string(), status);
        }
    }
}

/// Resolve a configuration-relative path without allowing escapes.
pub fn safe_config_path(base: &Path, name: &str) -> Option<PathBuf> {
    wiregate_domain::validate::validate_interface_name(name).ok()?;
    Some(base.join(format!("{name}.conf")))
}
