// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Long-running background workers.
//!
//! The workers mirror `wiregate/dashboard.py` and the Python manager threads:
//! peer statistics sampling, peer-job scheduling, `.conf` mtime reconciliation,
//! system metrics sampling, and tunnel supervision. Every loop is cancellable
//! and reports execution timings through `SystemMetrics`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, NaiveDateTime};
use serde_json::{json, Map, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiregate_api::routes::{peers, tunnels};
use wiregate_api::state::AppState;
use wiregate_domain::config_file::Protocol;
use wiregate_store::{records, PeerRepository};
use wiregate_system::stats::TransferState;
use wiregate_system::{peer_stat_updates, PeerTransferState, TunnelSupervisor, WgVariant};

const STATS_INTERVAL: Duration = Duration::from_secs(2);
const JOBS_INTERVAL: Duration = Duration::from_secs(15);
const CONFIG_INTERVAL: Duration = Duration::from_secs(2);
const METRICS_INTERVAL: Duration = Duration::from_secs(1);
const TUNNELS_INTERVAL: Duration = Duration::from_secs(15);

/// Handle to every background worker, used for graceful shutdown.
pub struct BackgroundTasks {
    cancellation: CancellationToken,
    handles: Vec<JoinHandle<()>>,
}

impl BackgroundTasks {
    pub fn spawn(state: Arc<AppState>) -> Self {
        let cancellation = CancellationToken::new();
        for name in [
            "stats_sampler",
            "peer_jobs",
            "config_watcher",
            "system_metrics",
            "tunnel_supervisor",
        ] {
            state.set_task_status(
                name,
                json!({
                    "running": true,
                    "crashed": false,
                    "success": true,
                    "duration_seconds": 0.0,
                    "timestamp": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                }),
            );
        }
        let handles = vec![
            spawn_stats_sampler(state.clone(), cancellation.clone()),
            spawn_job_scheduler(state.clone(), cancellation.clone()),
            spawn_config_watcher(state.clone(), cancellation.clone()),
            spawn_system_metrics(state.clone(), cancellation.clone()),
            spawn_tunnel_supervisor(state, cancellation.clone()),
        ];
        Self {
            cancellation,
            handles,
        }
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    pub async fn shutdown(self) {
        self.cancellation.cancel();
        for handle in self.handles {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
        }
    }
}

/// Spawn every background worker.
pub fn spawn_background_tasks(state: Arc<AppState>) -> BackgroundTasks {
    BackgroundTasks::spawn(state)
}

fn spawn_stats_sampler(state: Arc<AppState>, cancellation: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(STATS_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = ticker.tick() => {
                    let started = Instant::now();
                    let success = sample_peer_stats(&state).await;
                    finish_task(&state, "stats_sampler", started, success);
                }
            }
        }
        tracing::debug!("stats sampler stopped");
    })
}

async fn sample_peer_stats(state: &AppState) -> bool {
    let mut success = true;
    let names = state.configuration_names();
    for name in names {
        let Some(config) = state.configuration(&name) else {
            continue;
        };
        if !config.status {
            continue;
        }
        let variant = variant(&config);
        let dump = match state.wg.show_dump(&name, variant).await {
            Ok(dump) => dump,
            Err(error) => {
                tracing::debug!(configuration = %name, %error, "wg show dump failed");
                success = false;
                continue;
            }
        };
        let repository = PeerRepository::new(&state.store, &name);
        let stored = match repository.list().await {
            Ok(peers) => peers,
            Err(error) => {
                tracing::warn!(configuration = %name, %error, "failed to load peers for stats");
                success = false;
                continue;
            }
        };
        let transfer_states = stored
            .iter()
            .map(|peer| PeerTransferState {
                public_key: peer.id.clone(),
                transfer: TransferState {
                    total_receive: peer.total_receive,
                    total_sent: peer.total_sent,
                    cumu_receive: peer.cumu_receive,
                    cumu_sent: peer.cumu_sent,
                },
            })
            .collect::<Vec<_>>();
        let updates = peer_stat_updates(&dump, &transfer_states, Local::now());
        let mut in_memory = HashMap::new();
        for update in updates {
            let mut fields = Map::new();
            fields.insert("latest_handshake".into(), json!(update.latest_handshake));
            fields.insert("status".into(), json!(update.status));
            fields.insert("endpoint".into(), json!(update.endpoint));
            if let Some(transfer) = &update.transfer {
                fields.insert("total_receive".into(), json!(transfer.total_receive));
                fields.insert("total_sent".into(), json!(transfer.total_sent));
                fields.insert("total_data".into(), json!(transfer.total_data));
                fields.insert("cumu_receive".into(), json!(transfer.cumu_receive));
                fields.insert("cumu_sent".into(), json!(transfer.cumu_sent));
                fields.insert("cumu_data".into(), json!(transfer.cumu_data));
            }
            if let Err(error) = repository.update_fields(&update.public_key, &fields).await {
                tracing::warn!(
                    configuration = %name,
                    peer = %update.public_key,
                    %error,
                    "failed to persist peer stats"
                );
                success = false;
                continue;
            }
            in_memory.insert(update.public_key, (fields, update.endpoint));
        }
        if !in_memory.is_empty() {
            if let Ok(mut registry) = state.configs.write() {
                if let Some(config) = registry.get_mut(&name) {
                    for peer in config.peers.iter_mut() {
                        let Some((fields, endpoint)) = in_memory.get(&peer.id) else {
                            continue;
                        };
                        peer.endpoint = endpoint.clone();
                        apply_status_fields(peer, fields);
                    }
                }
            }
        }
    }
    success
}

fn apply_status_fields(peer: &mut wiregate_domain::Peer, fields: &Map<String, Value>) {
    if let Some(value) = fields.get("latest_handshake").and_then(Value::as_str) {
        peer.latest_handshake = value.to_string();
    }
    if let Some(value) = fields.get("status").and_then(Value::as_str) {
        peer.status = value.to_string();
    }
    if let Some(value) = fields.get("total_receive").and_then(Value::as_f64) {
        peer.total_receive = value;
    }
    if let Some(value) = fields.get("total_sent").and_then(Value::as_f64) {
        peer.total_sent = value;
    }
    if let Some(value) = fields.get("total_data").and_then(Value::as_f64) {
        peer.total_data = value;
    }
    if let Some(value) = fields.get("cumu_receive").and_then(Value::as_f64) {
        peer.cumu_receive = value;
    }
    if let Some(value) = fields.get("cumu_sent").and_then(Value::as_f64) {
        peer.cumu_sent = value;
    }
    if let Some(value) = fields.get("cumu_data").and_then(Value::as_f64) {
        peer.cumu_data = value;
    }
}

fn variant(config: &wiregate_domain::Configuration) -> WgVariant {
    match config.protocol() {
        Protocol::AmneziaWg => WgVariant::Awg,
        Protocol::WireGuard => WgVariant::Wg,
    }
}

fn spawn_job_scheduler(state: Arc<AppState>, cancellation: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        // The Python scheduler waits ten seconds before its first pass.
        tokio::select! {
            _ = cancellation.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(10)) => {}
        }
        let mut ticker = tokio::time::interval(JOBS_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = ticker.tick() => {
                    let started = Instant::now();
                    let success = run_jobs(&state).await;
                    finish_task(&state, "peer_jobs", started, success);
                }
            }
        }
        tracing::debug!("peer job scheduler stopped");
    })
}

async fn run_jobs(state: &Arc<AppState>) -> bool {
    let Ok(jobs_list) = state.store.list(&records::jobs_table()).await else {
        return false;
    };
    let mut success = true;
    for job in jobs_list {
        if job_expired(&job) {
            continue;
        }
        let result = run_job(state, &job).await;
        match result {
            Ok(()) => {}
            Err(error) => {
                success = false;
                let job_label = job.get("JobID").and_then(Value::as_str).unwrap_or_default();
                tracing::warn!(job = %job_label, %error, "peer job execution failed");
                if let Some(id) = job.get("JobID").and_then(Value::as_str) {
                    let _ =
                        write_job_log(state, id, false, format!("Job execution failed: {error}"))
                            .await;
                }
            }
        }
    }
    success
}

fn job_expired(job: &Map<String, Value>) -> bool {
    let Some(value) = job.get("ExpireDate").and_then(Value::as_str) else {
        return false;
    };
    if value.trim().is_empty() {
        return false;
    }
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .map(|expire| Local::now().naive_local() > expire)
        .unwrap_or(false)
}

fn job_text<'a>(job: &'a Map<String, Value>, key: &str) -> &'a str {
    job.get(key).and_then(Value::as_str).unwrap_or_default()
}

async fn run_job(state: &Arc<AppState>, job: &Map<String, Value>) -> Result<(), String> {
    let job_id = job_text(job, "JobID").to_string();
    let configuration_name = job_text(job, "Configuration").to_string();
    let peer_id = job_text(job, "Peer").to_string();
    let field = job_text(job, "Field").to_string();
    let operator = job_text(job, "Operator").to_string();
    let value = job_text(job, "Value").to_string();
    let action = job_text(job, "Action").to_string();

    let Some(config) = state.configuration(&configuration_name) else {
        return Err(format!(
            "Configuration {configuration_name} not found for job {job_id}"
        ));
    };

    if field == "weekly" {
        return run_weekly_job(state, job, &configuration_name, &peer_id, &value).await;
    }

    let repository = PeerRepository::new(&state.store, &configuration_name);
    let peer = config
        .peers
        .iter()
        .chain(config.restricted_peers.iter())
        .find(|peer| peer.id == peer_id)
        .cloned();
    let Some(peer) = peer else {
        // A missing peer can never satisfy the job. Python deletes it.
        delete_job(state, &job_id).await;
        let _ = write_job_log(
            state,
            &job_id,
            false,
            format!("Peer {peer_id} not found in configuration {configuration_name}"),
        )
        .await;
        return Ok(());
    };

    let triggered = if matches!(
        field.as_str(),
        "total_receive" | "total_sent" | "total_data"
    ) {
        let metric = field.trim_start_matches("total_");
        let current = match metric {
            "receive" => peer.total_receive + peer.cumu_receive,
            "sent" => peer.total_sent + peer.cumu_sent,
            _ => peer.total_data + peer.cumu_data,
        };
        let threshold = if action == "rate_limit" {
            serde_json::from_str::<Value>(&value)
                .ok()
                .and_then(|rates| rates.get("threshold").and_then(Value::as_f64))
                .unwrap_or(0.0)
        } else {
            match value.trim().parse::<f64>() {
                Ok(number) => number,
                Err(_) => {
                    let _ = write_job_log(
                        state,
                        &job_id,
                        false,
                        format!("Invalid value format for job {job_id}: {value}"),
                    )
                    .await;
                    delete_job(state, &job_id).await;
                    return Ok(());
                }
            }
        };
        compare(current, threshold, &operator)
    } else {
        let now = Local::now().naive_local();
        let Ok(target) = NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S") else {
            let _ = write_job_log(
                state,
                &job_id,
                false,
                format!("Invalid date format for job {job_id}: {value}"),
            )
            .await;
            delete_job(state, &job_id).await;
            return Ok(());
        };
        compare_datetime(now, target, &operator)
    };

    if !triggered {
        return Ok(());
    }

    let (action_success, message) = match action.as_str() {
        "restrict" => match peers::restrict_peer(state, &configuration_name, &peer_id).await {
            Ok(true) => (true, "restricted".to_string()),
            Ok(false) => (false, "peer is not active".to_string()),
            Err(error) => (false, error.to_string()),
        },
        "allow" => match peers::allow_peer(state, &configuration_name, &peer_id).await {
            Ok(true) => (true, "unrestricted".to_string()),
            Ok(false) => (false, "peer is not restricted".to_string()),
            Err(error) => (false, error.to_string()),
        },
        "delete" => match peers::delete_peer(state, &configuration_name, &peer_id).await {
            Ok(true) => (true, "deleted".to_string()),
            Ok(false) => (false, "peer does not exist".to_string()),
            Err(error) => (false, error.to_string()),
        },
        "rate_limit" => apply_rate_limit(state, &config, &repository, &peer, &value).await,
        _ => (false, "Unknown action".to_string()),
    };

    if action_success {
        write_job_log(
            state,
            &job_id,
            true,
            format!(
                "Peer {peer_id} from {configuration_name} is successfully {}.",
                past_tense(&action)
            ),
        )
        .await;
        delete_job(state, &job_id).await;
    } else {
        write_job_log(
            state,
            &job_id,
            false,
            format!("Peer {peer_id} from {configuration_name} failed {action}ed: {message}"),
        )
        .await;
    }
    Ok(())
}

async fn run_weekly_job(
    state: &Arc<AppState>,
    job: &Map<String, Value>,
    config_name: &str,
    peer_id: &str,
    value: &str,
) -> Result<(), String> {
    let job_id = job_text(job, "JobID").to_string();
    let now = Local::now();
    let weekday = now.format("%u").to_string().parse::<u32>().unwrap_or(1) - 1;
    let clock = now.format("%H:%M").to_string();
    let in_window = weekly_window(value, weekday, &clock);
    let repository = PeerRepository::new(&state.store, config_name);
    let restricted = repository
        .list_restricted()
        .await
        .map_err(|error| error.to_string())?
        .iter()
        .any(|peer| peer.id == peer_id);

    if in_window && !restricted {
        match peers::restrict_peer(state, config_name, peer_id).await {
            Ok(true) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    true,
                    format!(
                        "Peer {peer_id} from {config_name} is successfully restricted (weekly schedule)"
                    ),
                )
                .await;
            }
            Ok(false) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    false,
                    format!("Failed to restrict peer {peer_id}: peer is not active"),
                )
                .await;
            }
            Err(error) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    false,
                    format!("Failed to restrict peer {peer_id}: {error}"),
                )
                .await;
            }
        }
    } else if !in_window && restricted {
        match peers::allow_peer(state, config_name, peer_id).await {
            Ok(true) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    true,
                    format!(
                        "Peer {peer_id} from {config_name} is successfully unrestricted (weekly schedule)"
                    ),
                )
                .await;
            }
            Ok(false) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    false,
                    format!("Failed to unrestrict peer {peer_id}: peer is not restricted"),
                )
                .await;
            }
            Err(error) => {
                write_job_log(
                    state.as_ref(),
                    &job_id,
                    false,
                    format!("Failed to unrestrict peer {peer_id}: {error}"),
                )
                .await;
            }
        }
    }
    Ok(())
}

async fn apply_rate_limit(
    state: &AppState,
    config: &wiregate_domain::Configuration,
    repository: &PeerRepository<'_>,
    peer: &wiregate_domain::Peer,
    value: &str,
) -> (bool, String) {
    let parsed = match serde_json::from_str::<Value>(value) {
        Ok(value) => value,
        Err(error) => return (false, format!("invalid rate limit value: {error}")),
    };
    let upload = rate_value(parsed.get("upload_rate"));
    let download = rate_value(parsed.get("download_rate"));
    let scheduler = parsed
        .get("scheduler_type")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("htb");
    let protocol = match config.protocol() {
        Protocol::AmneziaWg => "awg",
        Protocol::WireGuard => "wg",
    };
    let outcome = state
        .weir
        .apply(wiregate_system::PeerLimitRequest {
            interface: &config.name,
            protocol,
            peer: &peer.id,
            upload_rate: upload,
            download_rate: download,
            allowed_ips: &peer.allowed_ip,
            scheduler,
        })
        .await;
    if outcome.success {
        let mut fields = Map::new();
        fields.insert("upload_rate_limit".into(), json!(upload));
        fields.insert("download_rate_limit".into(), json!(download));
        fields.insert("scheduler_type".into(), json!(scheduler));
        let _ = repository.update_fields(&peer.id, &fields).await;
        // Keep the in-memory configuration in sync so an immediate
        // get_peer_rate_limit readback reflects the scheduled limit.
        if let Some(mut current) = state.configuration(&config.name) {
            if let Some(target) = current
                .peers
                .iter_mut()
                .chain(current.restricted_peers.iter_mut())
                .find(|item| item.id == peer.id)
            {
                target.upload_rate_limit = upload;
                target.download_rate_limit = download;
                target.scheduler_type = scheduler.to_string();
            }
            state.store_configuration(current);
        }
    }
    (outcome.success, outcome.message)
}

fn rate_value(value: Option<&Value>) -> i64 {
    value
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|number| number as i64))
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0)
}

fn past_tense(action: &str) -> String {
    match action {
        "allow" => "unrestricted".to_string(),
        "restrict" => "restricted".to_string(),
        "delete" => "deleted".to_string(),
        "rate_limit" => "rate limited".to_string(),
        other => format!("{other}ed"),
    }
}

fn compare(left: f64, right: f64, operator: &str) -> bool {
    match operator {
        "eq" => left == right,
        "neq" => left != right,
        "lgt" => left > right,
        "lst" => left < right,
        _ => false,
    }
}

fn compare_datetime(left: NaiveDateTime, right: NaiveDateTime, operator: &str) -> bool {
    match operator {
        "eq" => left == right,
        "neq" => left != right,
        "lgt" => left > right,
        "lst" => left < right,
        _ => false,
    }
}

/// Match Python's `_runWeeklyJob` window semantics: `day:HH:MM-HH:MM`.
fn weekly_window(value: &str, weekday: u32, clock: &str) -> bool {
    value.split(',').any(|schedule| {
        let Some((day, rest)) = schedule.trim().split_once(':') else {
            return false;
        };
        let Ok(day) = day.trim().parse::<u32>() else {
            return false;
        };
        let Some((start, end)) = rest.split_once('-') else {
            return false;
        };
        let start = start.trim().get(..5).unwrap_or(start.trim());
        let end = end.trim().get(..5).unwrap_or(end.trim());
        day == weekday && start <= clock && clock <= end
    })
}

async fn delete_job(state: &AppState, job_id: &str) {
    let _ = state.store.delete(&records::jobs_table(), job_id).await;
}

async fn write_job_log(state: &AppState, job_id: &str, status: bool, message: String) {
    let log_id = Uuid::new_v4().to_string();
    let mut record = Map::new();
    record.insert("id".into(), json!(log_id));
    record.insert("LogID".into(), json!(log_id));
    record.insert("JobID".into(), json!(job_id));
    record.insert(
        "LogDate".into(),
        json!(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
    );
    record.insert("Status".into(), json!(status));
    record.insert("Message".into(), json!(message));
    if let Err(error) = state
        .store
        .insert(&records::job_logs_table(), &record)
        .await
    {
        tracing::warn!(%error, "failed to write peer job log");
    }
}

fn spawn_config_watcher(state: Arc<AppState>, cancellation: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut known = config_mtimes(&state);
        let mut pending = HashMap::new();
        let mut ticker = tokio::time::interval(CONFIG_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = ticker.tick() => {
                    let current = config_mtimes(&state);
                    if current == known {
                        continue;
                    }
                    // Wait for a second unchanged scan so a writer that is
                    // updating both the .conf and database can settle first.
                    if current != pending {
                        pending = current;
                        continue;
                    }
                    let started = Instant::now();
                    state.reload_configurations().await;
                    known = config_mtimes(&state);
                    pending.clear();
                    finish_task(&state, "config_watcher", started, true);
                    tracing::info!(configurations = state.configuration_names().len(), "configuration files reloaded");
                }
            }
        }
        tracing::debug!("configuration watcher stopped");
    })
}

fn config_mtimes(state: &AppState) -> HashMap<PathBuf, Option<SystemTime>> {
    let mut result = HashMap::new();
    let directory = state.conf_dir();
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return result;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("conf") {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        result.insert(path, modified);
    }
    result
}

fn spawn_system_metrics(state: Arc<AppState>, cancellation: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(METRICS_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = ticker.tick() => {
                    let started = Instant::now();
                    let snapshot = {
                        let mut collector = match state.metrics.lock() {
                            Ok(collector) => collector,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        collector.websocket_snapshot()
                    };
                    state.telemetry.record_system(
                        snapshot.cpu.cpu_percent as f64,
                        snapshot.memory.virtual_memory.percent,
                    );
                    finish_task(&state, "system_metrics", started, true);
                }
            }
        }
        tracing::debug!("system metrics sampler stopped");
    })
}

fn spawn_tunnel_supervisor(
    state: Arc<AppState>,
    cancellation: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TUNNELS_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = ticker.tick() => {
                    let started = Instant::now();
                    let mut success = true;
                    if let Err(error) = tunnels::ensure_all_wgtcptunnel(&state).await {
                        success = false;
                        tracing::warn!(%error, "failed to reconcile wg-tcp-tunnel routes");
                    }
                    if let Err(error) = tunnels::reconcile_all_cloudflare(&state).await {
                        success = false;
                        tracing::warn!(%error, "failed to reconcile Cloudflare tunnel");
                    }
                    finish_task(&state, "tunnel_supervisor", started, success);
                }
            }
        }
        tracing::debug!("tunnel supervisor stopped");
    })
}

fn finish_task(state: &AppState, name: &str, started: Instant, success: bool) {
    let elapsed = started.elapsed().as_secs_f64();
    state.telemetry.record_task(name, elapsed, success);
    state.set_task_status(
        name,
        json!({
            "running": true,
            "crashed": false,
            "success": success,
            "duration_seconds": elapsed,
            "timestamp": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        }),
    );
}

/// Stop every supervised process. Called during graceful shutdown.
pub async fn shutdown_supervisors(state: &AppState) {
    stop_map(&state.tunnels).await;
    stop_map(&state.cloudflare).await;
    stop_map(&state.tor).await;
}

async fn stop_map(supervisors: &tokio::sync::Mutex<HashMap<String, TunnelSupervisor>>) {
    let mut supervisors = supervisors.lock().await;
    for (_, mut supervisor) in supervisors.drain() {
        let _ = supervisor.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiregate_api::routes::jobs;

    #[test]
    fn weekly_windows_match_python() {
        assert!(weekly_window("0:08:00-12:00", 0, "08:00"));
        assert!(weekly_window("0:08:00-12:00", 0, "12:00"));
        assert!(!weekly_window("0:08:00-12:00", 0, "12:01"));
        assert!(!weekly_window("0:08:00-12:00", 1, "09:00"));
        assert!(weekly_window("1:00:00-23:59,4:00:00-23:59", 4, "12:30"));
    }

    #[test]
    fn operators_match_python() {
        assert!(compare(2.0, 2.0, "eq"));
        assert!(compare(3.0, 2.0, "lgt"));
        assert!(compare(1.0, 2.0, "lst"));
        assert!(compare(1.0, 2.0, "neq"));
        assert!(!compare(1.0, 2.0, "unknown"));
    }

    #[test]
    fn job_actions_are_logged_in_past_tense() {
        assert_eq!(past_tense("restrict"), "restricted");
        assert_eq!(past_tense("allow"), "unrestricted");
        assert_eq!(past_tense("rate_limit"), "rate limited");
    }

    #[test]
    fn jobs_interface_is_used_for_comparisons() {
        let now = Local::now().naive_local();
        assert!(jobs::should_run(
            &Map::from_iter([
                ("Field".to_string(), json!("date")),
                ("Operator".to_string(), json!("lgt")),
                (
                    "Value".to_string(),
                    json!((now - chrono::Duration::seconds(10))
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string())
                ),
            ]),
            now
        ));
    }
}
