// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! `wg-tcp-tunnel` entry point.
//!
//! Responsibilities:
//!
//! - Parse CLI + env (via `cli`).
//! - Decide between server (tcp2udp) and client (udp2tcp) mode.
//! - Build a tokio runtime whose worker-thread count and CPU affinity match
//!   the C++ binary's `WG_TCP_TUNNEL_THREADS` / `WG_TCP_TUNNEL_CPU_AFFINITY`
//!   behaviour.
//! - Install a ctrl-C / SIGTERM handler that unblocks `main`.

use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use tracing::{error, info, warn};
use wg_tcp_tunnel::{
    cli::{env_truthy, parse_cpu_affinity, Cli},
    logging, tcp2udp, udp2tcp,
};

fn main() -> ExitCode {
    let (cli, dst_hostname) = Cli::parse_with_extras();

    let systemd = std::env::var_os("INVOCATION_ID").is_some();
    logging::init(cli.verbose_count(), systemd);

    if let Err(e) = validate_combination(&cli) {
        eprintln!("wg-tcp-tunnel: {e}");
        return ExitCode::from(1);
    }

    let threads = resolve_thread_count();
    let affinity = resolve_affinity();

    info!(threads, "starting runtime");

    let result = build_runtime(threads, affinity).block_on(run_main(cli, dst_hostname));

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("fatal: {e}");
            ExitCode::from(1)
        }
    }
}

fn validate_combination(cli: &Cli) -> Result<(), String> {
    match (cli.is_server(), cli.is_client()) {
        (true, true) => Err(
            "cannot run in both server (--src-tcp/--dst-udp) and client \
             (--src-udp/--dst-tcp) modes at once"
                .into(),
        ),
        (false, false) => Err(
            "one of '--src-tcp' && '--dst-udp' or '--src-udp' && '--dst-tcp' must be given".into(),
        ),
        _ => {
            if cli.tls && cli.is_server() && (cli.tls_cert.is_none() || cli.tls_key.is_none()) {
                return Err("TLS server mode requires --tls-cert and --tls-key".into());
            }
            if !cli.tls && (cli.tls_cert.is_some() || cli.tls_key.is_some() || cli.tls_ca.is_some())
            {
                return Err("TLS certificate options require --tls to be enabled".into());
            }
            if !cli.web_socket && !cli.web_socket_header.is_empty() {
                return Err(
                    "--web-socket-header can only be used with --web-socket enabled".into(),
                );
            }
            Ok(())
        }
    }
}

fn resolve_thread_count() -> usize {
    // Honour WG_TCP_TUNNEL_THREADS; fall back to hardware_concurrency.
    if let Ok(raw) = std::env::var("WG_TCP_TUNNEL_THREADS") {
        match raw.trim().parse::<usize>() {
            Ok(n) if n > 0 => return n,
            _ => eprintln!("wg-tcp-tunnel: invalid WG_TCP_TUNNEL_THREADS={raw}"),
        }
    }
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn resolve_affinity() -> Vec<usize> {
    std::env::var("WG_TCP_TUNNEL_CPU_AFFINITY")
        .ok()
        .and_then(|s| parse_cpu_affinity(&s).ok())
        .unwrap_or_default()
}

fn build_runtime(threads: usize, affinity: Vec<usize>) -> tokio::runtime::Runtime {
    if threads <= 1 {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current-thread runtime");
    }

    let affinity_for_threads = affinity.clone();
    let cores: Vec<core_affinity::CoreId> = core_affinity::get_core_ids().unwrap_or_default();

    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .thread_name("wgtt-worker")
        .on_thread_start(move || {
            pin_current_thread(&affinity_for_threads, &cores);
        })
        .build()
        .expect("multi-thread runtime")
}

fn pin_current_thread(affinity: &[usize], cores: &[core_affinity::CoreId]) {
    if cores.is_empty() {
        return;
    }
    let tid = thread_id_index();
    let core = if affinity.is_empty() {
        cores[tid % cores.len()]
    } else {
        let idx = affinity[tid % affinity.len()];
        cores
            .iter()
            .find(|c| c.id == idx)
            .copied()
            .unwrap_or(cores[tid % cores.len()])
    };
    if !core_affinity::set_for_current(core) {
        warn!(core_id = core.id, "failed to set CPU affinity");
    }
}

// Use the last 32 bits of the OS thread id as a round-robin index. This
// matches the C++ `i % hw_concurrency` pattern closely enough for our
// purposes without maintaining an atomic counter.
fn thread_id_index() -> usize {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    thread::current().id().hash(&mut hasher);
    hasher.finish() as usize
}

async fn run_main(cli: Cli, dst_hostname: Option<String>) -> std::io::Result<()> {
    // Drop `ENABLE_WARMUP` env parsing early for logging purposes only.
    if std::env::var("ENABLE_WARMUP")
        .ok()
        .map(|s| env_truthy(&s))
        .unwrap_or(false)
    {
        info!("ENABLE_WARMUP=1");
    }

    let cli_arc = Arc::new(cli.clone());
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    let main_task = async move {
        if cli.is_server() {
            let cfg = tcp2udp::Tcp2UdpConfig::from_cli(&cli)?;
            tcp2udp::run(cfg, cli_arc).await
        } else {
            let cfg = udp2tcp::Udp2TcpConfig::from_cli(&cli, dst_hostname)?;
            udp2tcp::run(cfg, cli_arc).await
        }
    };

    #[cfg(unix)]
    {
        tokio::select! {
            r = main_task => r,
            _ = ctrl_c => {
                info!("ctrl-c received, exiting");
                Ok(())
            }
            _ = sigterm.recv() => {
                info!("SIGTERM received, exiting");
                Ok(())
            }
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            r = main_task => r,
            _ = ctrl_c => {
                info!("ctrl-c received, exiting");
                Ok(())
            }
        }
    }
}
