// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Background-task and database query performance metrics.
//!
//! Mirrors `modules/Metrics/SystemMetrics.py`: bounded in-memory deques per
//! task/table plus a one-second system resource ring buffer. The counters are
//! process-local in simple mode and are exposed through `/api/metrics*`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_ENTRIES: usize = 1000;
const MAX_SYSTEM_ENTRIES: usize = 3600;

#[derive(Debug, Clone)]
struct TaskRecord {
    execution_time: f64,
    success: bool,
    timestamp: f64,
}

#[derive(Debug, Clone)]
struct DbRecord {
    execution_time: f64,
    success: bool,
    timestamp: f64,
}

#[derive(Debug, Clone)]
struct SystemRecord {
    cpu_percent: f64,
    memory_percent: f64,
    timestamp: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskSummary {
    pub total_executions: usize,
    pub successful: usize,
    pub failed: usize,
    pub success_rate: f64,
    pub avg_execution_time: f64,
    pub min_execution_time: f64,
    pub max_execution_time: f64,
    pub p95_execution_time: f64,
    pub p99_execution_time: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbSummary {
    pub total_queries: usize,
    pub successful: usize,
    pub failed: usize,
    pub success_rate: f64,
    pub avg_execution_time: f64,
    pub min_execution_time: f64,
    pub max_execution_time: f64,
    pub p95_execution_time: f64,
    pub p99_execution_time: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PercentileSummary {
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub p95: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemSummary {
    pub cpu: PercentileSummary,
    pub memory: PercentileSummary,
    pub samples: usize,
}

#[derive(Default)]
pub struct SystemMetrics {
    tasks: Mutex<HashMap<String, VecDeque<TaskRecord>>>,
    database: Mutex<HashMap<String, VecDeque<DbRecord>>>,
    system: Mutex<VecDeque<SystemRecord>>,
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or_default()
}

fn percentile(values: &mut [f64], percent: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((percent / 100.0) * values.len() as f64).ceil() as usize;
    values[rank.saturating_sub(1).min(values.len() - 1)]
}

#[allow(clippy::type_complexity)]
fn aggregate(values: &[f64]) -> (f64, f64, f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0, 0.0, 0.0);
    }
    let sum: f64 = values.iter().sum();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut sorted = values.to_vec();
    let p95 = percentile(&mut sorted, 95.0);
    let mut sorted = values.to_vec();
    let p99 = percentile(&mut sorted, 99.0);
    (sum / values.len() as f64, min, max, p95, p99)
}

impl SystemMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_task(&self, task_name: &str, execution_time: f64, success: bool) {
        let Ok(mut tasks) = self.tasks.lock() else {
            return;
        };
        let entries = tasks.entry(task_name.to_string()).or_default();
        entries.push_back(TaskRecord {
            execution_time,
            success,
            timestamp: now(),
        });
        while entries.len() > MAX_ENTRIES {
            entries.pop_front();
        }
    }

    pub fn record_db(
        &self,
        table_name: &str,
        query_type: &str,
        execution_time: f64,
        success: bool,
    ) {
        let Ok(mut database) = self.database.lock() else {
            return;
        };
        let entries = database
            .entry(format!("{table_name}:{query_type}"))
            .or_default();
        entries.push_back(DbRecord {
            execution_time,
            success,
            timestamp: now(),
        });
        while entries.len() > MAX_ENTRIES {
            entries.pop_front();
        }
    }

    pub fn record_system(&self, cpu_percent: f64, memory_percent: f64) {
        let Ok(mut system) = self.system.lock() else {
            return;
        };
        system.push_back(SystemRecord {
            cpu_percent,
            memory_percent,
            timestamp: now(),
        });
        while system.len() > MAX_SYSTEM_ENTRIES {
            system.pop_front();
        }
    }

    pub fn task_summary(
        &self,
        task_name: Option<&str>,
        time_window: u64,
    ) -> HashMap<String, TaskSummary> {
        let cutoff = now() - time_window as f64;
        let Ok(tasks) = self.tasks.lock() else {
            return HashMap::new();
        };
        let mut output = HashMap::new();
        for (name, entries) in tasks.iter() {
            if task_name.map(|filter| filter != name).unwrap_or(false) {
                continue;
            }
            let recent: Vec<&TaskRecord> = entries
                .iter()
                .filter(|entry| entry.timestamp >= cutoff)
                .collect();
            if recent.is_empty() {
                continue;
            }
            let times: Vec<f64> = recent.iter().map(|entry| entry.execution_time).collect();
            let successes = recent.iter().filter(|entry| entry.success).count();
            let (avg, min, max, p95, p99) = aggregate(&times);
            output.insert(
                name.clone(),
                TaskSummary {
                    total_executions: recent.len(),
                    successful: successes,
                    failed: recent.len() - successes,
                    success_rate: successes as f64 / recent.len() as f64 * 100.0,
                    avg_execution_time: avg,
                    min_execution_time: min,
                    max_execution_time: max,
                    p95_execution_time: p95,
                    p99_execution_time: p99,
                },
            );
        }
        output
    }

    pub fn db_summary(
        &self,
        table_name: Option<&str>,
        time_window: u64,
    ) -> HashMap<String, DbSummary> {
        let cutoff = now() - time_window as f64;
        let Ok(database) = self.database.lock() else {
            return HashMap::new();
        };
        let mut output = HashMap::new();
        for (key, entries) in database.iter() {
            if table_name
                .map(|filter| !key.starts_with(&format!("{filter}:")))
                .unwrap_or(false)
            {
                continue;
            }
            let recent: Vec<&DbRecord> = entries
                .iter()
                .filter(|entry| entry.timestamp >= cutoff)
                .collect();
            if recent.is_empty() {
                continue;
            }
            let times: Vec<f64> = recent.iter().map(|entry| entry.execution_time).collect();
            let successes = recent.iter().filter(|entry| entry.success).count();
            let (avg, min, max, p95, p99) = aggregate(&times);
            output.insert(
                key.clone(),
                DbSummary {
                    total_queries: recent.len(),
                    successful: successes,
                    failed: recent.len() - successes,
                    success_rate: successes as f64 / recent.len() as f64 * 100.0,
                    avg_execution_time: avg,
                    min_execution_time: min,
                    max_execution_time: max,
                    p95_execution_time: p95,
                    p99_execution_time: p99,
                },
            );
        }
        output
    }

    pub fn system_summary(&self, time_window: u64) -> Option<SystemSummary> {
        let cutoff = now() - time_window as f64;
        let Ok(system) = self.system.lock() else {
            return None;
        };
        let recent: Vec<&SystemRecord> = system
            .iter()
            .filter(|entry| entry.timestamp >= cutoff)
            .collect();
        if recent.is_empty() {
            return None;
        }
        let cpu: Vec<f64> = recent.iter().map(|entry| entry.cpu_percent).collect();
        let memory: Vec<f64> = recent.iter().map(|entry| entry.memory_percent).collect();
        let summarize = |values: &[f64]| {
            let (avg, min, max, p95, _) = aggregate(values);
            PercentileSummary { avg, min, max, p95 }
        };
        Some(SystemSummary {
            cpu: summarize(&cpu),
            memory: summarize(&memory),
            samples: recent.len(),
        })
    }

    pub fn cleanup(&self) -> usize {
        let cutoff = now() - 24.0 * 3600.0;
        let mut removed = 0;
        if let Ok(mut tasks) = self.tasks.lock() {
            for entries in tasks.values_mut() {
                let before = entries.len();
                entries.retain(|entry| entry.timestamp >= cutoff);
                removed += before - entries.len();
            }
        }
        if let Ok(mut database) = self.database.lock() {
            for entries in database.values_mut() {
                let before = entries.len();
                entries.retain(|entry| entry.timestamp >= cutoff);
                removed += before - entries.len();
            }
        }
        if let Ok(mut system) = self.system.lock() {
            let before = system.len();
            system.retain(|entry| entry.timestamp >= cutoff);
            removed += before - system.len();
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_and_cleanup() {
        let metrics = SystemMetrics::new();
        metrics.record_task("refresh", 0.25, true);
        metrics.record_task("refresh", 0.75, false);
        metrics.record_db("peers", "select", 0.01, true);
        metrics.record_system(12.0, 40.0);
        let tasks = metrics.task_summary(Some("refresh"), 3600);
        let task = tasks.get("refresh").unwrap();
        assert_eq!(task.total_executions, 2);
        assert_eq!(task.failed, 1);
        assert!((task.avg_execution_time - 0.5).abs() < f64::EPSILON);
        assert_eq!(metrics.db_summary(None, 3600).len(), 1);
        assert_eq!(metrics.system_summary(3600).unwrap().samples, 1);
        assert_eq!(metrics.cleanup(), 0);
    }
}
