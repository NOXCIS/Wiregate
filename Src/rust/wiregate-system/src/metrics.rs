// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Host metrics exposed by `/systemStatus` and the `system_status` WebSocket
//! channel.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysinfo::{Disks, Networks, System};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuStatus {
    pub cpu_percent: f32,
    pub cpu_percent_per_cpu: Vec<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VirtualMemoryStatus {
    pub total: u64,
    pub available: u64,
    pub used: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SwapMemoryStatus {
    pub total: u64,
    pub used: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryStatus {
    pub virtual_memory: VirtualMemoryStatus,
    pub swap_memory: Option<SwapMemoryStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskStatus {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetworkStatus {
    pub byte_sent: u64,
    pub byte_recv: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessStatus {
    pub name: String,
    pub command: String,
    pub pid: u32,
    pub cpu_percent: f32,
    pub memory_percent: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessTop {
    pub cpu_top_10: Vec<ProcessStatus>,
    pub memory_top_10: Vec<ProcessStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemStatus {
    pub cpu: CpuStatus,
    pub memory: MemoryStatus,
    pub disk: BTreeMap<String, DiskStatus>,
    pub network: BTreeMap<String, NetworkStatus>,
    pub process: ProcessTop,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostInfo {
    pub hostname: String,
    pub os_name: String,
    pub os_version: String,
    pub kernel_version: String,
    pub uptime: u64,
    pub cpu_count: usize,
    pub physical_cpu_count: usize,
    pub total_memory: u64,
    pub total_swap: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebSocketCpu {
    pub cpu_percent: f32,
    pub cpu_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebSocketMemory {
    #[serde(rename = "VirtualMemory")]
    pub virtual_memory: VirtualMemoryStatus,
    #[serde(rename = "SwapMemory")]
    pub swap_memory: Option<SwapMemoryStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebSocketNetwork {
    pub bytes_sent: u64,
    pub bytes_recv: u64,
    pub packets_sent: u64,
    pub packets_recv: u64,
}

/// Compact payload broadcast on the `system_status` WebSocket channel.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebSocketSystemStatus {
    #[serde(rename = "CPU")]
    pub cpu: WebSocketCpu,
    #[serde(rename = "Memory")]
    pub memory: WebSocketMemory,
    #[serde(rename = "NetworkInterfaces")]
    pub network_interfaces: BTreeMap<String, WebSocketNetwork>,
}

#[derive(Debug, Default)]
pub struct MetricsCollector {
    system: System,
}

impl MetricsCollector {
    pub fn new() -> Self {
        let mut system = System::new_all();
        system.refresh_all();
        Self { system }
    }

    pub fn refresh(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system
            .refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    }

    pub fn snapshot(&mut self) -> SystemStatus {
        self.refresh();
        let total_memory = self.system.total_memory().max(1);
        let used_memory = self.system.used_memory();
        let available_memory = self.system.available_memory();
        let virtual_memory = VirtualMemoryStatus {
            total: total_memory,
            available: available_memory,
            used: used_memory,
            percent: (used_memory as f64 / total_memory as f64) * 100.0,
        };
        let total_swap = self.system.total_swap();
        let swap_memory = if total_swap > 0 {
            Some(SwapMemoryStatus {
                total: total_swap,
                used: self.system.used_swap(),
                percent: (self.system.used_swap() as f64 / total_swap as f64) * 100.0,
            })
        } else {
            None
        };

        let mut disk = BTreeMap::new();
        let disks = Disks::new_with_refreshed_list();
        for entry in disks.list() {
            let total = entry.total_space();
            if total == 0 {
                continue;
            }
            let free = entry.available_space();
            let used = total.saturating_sub(free);
            disk.insert(
                entry.mount_point().to_string_lossy().into_owned(),
                DiskStatus {
                    total,
                    used,
                    free,
                    percent: (used as f64 / total as f64) * 100.0,
                },
            );
        }

        let mut network = BTreeMap::new();
        let networks = Networks::new_with_refreshed_list();
        for (name, data) in networks.list() {
            if name == "lo" || name == "lo0" {
                continue;
            }
            network.insert(
                name.to_string(),
                NetworkStatus {
                    byte_sent: data.total_transmitted(),
                    byte_recv: data.total_received(),
                },
            );
        }

        let mut processes: Vec<ProcessStatus> = self
            .system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessStatus {
                name: process.name().to_string_lossy().into_owned(),
                command: process
                    .cmd()
                    .iter()
                    .map(|part| part.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
                pid: pid.as_u32(),
                cpu_percent: process.cpu_usage(),
                memory_percent: (process.memory() as f64 / total_memory as f64) * 100.0,
            })
            .collect();
        processes.sort_by(|left, right| {
            right
                .cpu_percent
                .partial_cmp(&left.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let cpu_top_10 = processes.iter().take(10).cloned().collect();
        processes.sort_by(|left, right| {
            right
                .memory_percent
                .partial_cmp(&left.memory_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let memory_top_10 = processes.into_iter().take(10).collect();

        SystemStatus {
            cpu: CpuStatus {
                cpu_percent: self.system.global_cpu_usage(),
                cpu_percent_per_cpu: self
                    .system
                    .cpus()
                    .iter()
                    .map(|cpu| cpu.cpu_usage())
                    .collect(),
            },
            memory: MemoryStatus {
                virtual_memory,
                swap_memory,
            },
            disk,
            network,
            process: ProcessTop {
                cpu_top_10,
                memory_top_10,
            },
        }
    }

    pub fn websocket_snapshot(&mut self) -> WebSocketSystemStatus {
        self.refresh();
        let total_memory = self.system.total_memory().max(1);
        let total_swap = self.system.total_swap();
        let mut network_interfaces = BTreeMap::new();
        let networks = Networks::new_with_refreshed_list();
        for (name, data) in networks.list() {
            network_interfaces.insert(
                name.to_string(),
                WebSocketNetwork {
                    bytes_sent: data.total_transmitted(),
                    bytes_recv: data.total_received(),
                    packets_sent: data.total_packets_transmitted(),
                    packets_recv: data.total_packets_received(),
                },
            );
        }
        WebSocketSystemStatus {
            cpu: WebSocketCpu {
                cpu_percent: self.system.global_cpu_usage(),
                cpu_count: self.system.cpus().len(),
            },
            memory: WebSocketMemory {
                virtual_memory: VirtualMemoryStatus {
                    total: total_memory,
                    available: self.system.available_memory(),
                    used: self.system.used_memory(),
                    percent: (self.system.used_memory() as f64 / total_memory as f64) * 100.0,
                },
                swap_memory: (total_swap > 0).then(|| SwapMemoryStatus {
                    total: total_swap,
                    used: self.system.used_swap(),
                    percent: (self.system.used_swap() as f64 / total_swap as f64) * 100.0,
                }),
            },
            network_interfaces,
        }
    }
}

pub fn host_info() -> HostInfo {
    let system = System::new();
    HostInfo {
        hostname: System::host_name().unwrap_or_default(),
        os_name: System::name().unwrap_or_default(),
        os_version: System::os_version().unwrap_or_default(),
        kernel_version: System::kernel_version().unwrap_or_default(),
        uptime: System::uptime(),
        cpu_count: System::physical_core_count().unwrap_or(0).max(
            std::thread::available_parallelism()
                .map(|v| v.get())
                .unwrap_or(0),
        ),
        physical_cpu_count: System::physical_core_count().unwrap_or(0),
        total_memory: system.total_memory(),
        total_swap: system.total_swap(),
    }
}

pub fn awg_kernel_module_loaded() -> bool {
    std::fs::read_to_string("/proc/modules")
        .map(|content| content.contains("amneziawg"))
        .unwrap_or(false)
}
