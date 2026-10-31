// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Peer schedule jobs and job logs, ported from `routes/peer_jobs_api.py`.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{Duration, Local, NaiveDateTime};
use serde_json::{json, Map, Value};
use uuid::Uuid;
use wiregate_store::records;
use wiregate_types::ApiResponse;

use crate::auth::AuthUser;
use crate::error::{fail, ok, ApiError};
use crate::state::AppState;

const VALID_FIELDS: &[&str] = &[
    "total_receive",
    "total_sent",
    "total_data",
    "date",
    "weekly",
];
const VALID_ACTIONS: &[&str] = &["allow", "restrict", "delete", "rate_limit"];
const VALID_OPERATORS: &[&str] = &["eq", "neq", "lgt", "lst"];

fn text(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn record_to_job(record: &Map<String, Value>) -> Value {
    json!({
        "JobID": record.get("JobID").cloned().unwrap_or(Value::Null),
        "Configuration": record.get("Configuration").cloned().unwrap_or(Value::Null),
        "Peer": record.get("Peer").cloned().unwrap_or(Value::Null),
        "Field": record.get("Field").cloned().unwrap_or(Value::Null),
        "Operator": record.get("Operator").cloned().unwrap_or(Value::Null),
        "Value": record.get("Value").cloned().unwrap_or(Value::Null),
        "CreationDate": record.get("CreationDate").cloned().unwrap_or(Value::Null),
        "ExpireDate": record.get("ExpireDate").cloned().unwrap_or(Value::Null),
        "Action": record.get("Action").cloned().unwrap_or(Value::Null),
    })
}

fn validate_weekly(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err("Weekly schedule cannot be empty".into());
    }
    let mut days = std::collections::HashSet::new();
    for schedule in value.split(',') {
        let schedule = schedule.trim();
        let Some((start, end)) = schedule.split_once('-') else {
            return Err(format!("Invalid time range format: {schedule}"));
        };
        let Some((day, start_time)) = start.split_once(':') else {
            return Err(format!("Invalid start time format: {start}"));
        };
        let day: u32 = day
            .trim()
            .parse()
            .map_err(|_| format!("Invalid day number: {day}"))?;
        if day > 6 {
            return Err("Weekly schedule day must be between 0 (Monday) and 6 (Sunday)".into());
        }
        if !days.insert(day) {
            return Err("Duplicate days are not allowed".into());
        }
        let parse_time = |text: &str| {
            let text = text.trim();
            let mut pieces = text.split(':');
            let hour: u32 = pieces
                .next()
                .ok_or_else(|| format!("Time must be in HH:MM format: {text}"))?
                .parse()
                .map_err(|_| format!("Time must be in HH:MM format: {text}"))?;
            let minute: u32 = pieces
                .next()
                .ok_or_else(|| format!("Time must be in HH:MM format: {text}"))?
                .parse()
                .map_err(|_| format!("Time must be in HH:MM format: {text}"))?;
            if hour > 23 || minute > 59 {
                return Err(format!("Time must be in HH:MM format: {text}"));
            }
            Ok(hour * 60 + minute)
        };
        let start_minutes = parse_time(start_time)?;
        let end_minutes = parse_time(end)?;
        if start_minutes >= end_minutes {
            return Err(format!(
                "Invalid time range for day {day}: end time must be after start time"
            ));
        }
    }
    Ok(())
}

pub async fn save_peer_schedule_job(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(job) = body.get("Job").and_then(Value::as_object) else {
        return Ok(Json(fail("Please specify job")));
    };
    for field in ["Field", "Action", "Value"] {
        if job
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        {
            return Ok(Json(fail(format!("Missing required field: {field}"))));
        }
    }
    let field = text(job, "Field");
    let action = text(job, "Action");
    let operator = text(job, "Operator");
    let value = text(job, "Value");
    if !VALID_FIELDS.contains(&field.as_str()) {
        return Ok(Json(fail(format!(
            "Invalid field: {field}. Must be one of: {}",
            VALID_FIELDS.join(", ")
        ))));
    }
    if !VALID_ACTIONS.contains(&action.as_str()) {
        return Ok(Json(fail(format!(
            "Invalid action: {action}. Must be one of: {}",
            VALID_ACTIONS.join(", ")
        ))));
    }
    if field != "weekly" {
        if operator.is_empty() {
            return Ok(Json(fail("Operator is required for non-weekly fields")));
        }
        if !VALID_OPERATORS.contains(&operator.as_str()) {
            return Ok(Json(fail(format!(
                "Invalid operator: {operator}. Must be one of: {}",
                VALID_OPERATORS.join(", ")
            ))));
        }
    } else if let Err(error) = validate_weekly(&value) {
        return Ok(Json(fail(error)));
    }
    if action == "rate_limit" {
        let Ok(rates) = serde_json::from_str::<Value>(&value) else {
            return Ok(Json(fail("Invalid rate limit format")));
        };
        let Some(rates) = rates.as_object() else {
            return Ok(Json(fail(
                "Invalid rate limit format. Must specify upload_rate and download_rate",
            )));
        };
        for key in ["upload_rate", "download_rate"] {
            let Some(number) = rates.get(key).and_then(Value::as_f64) else {
                return Ok(Json(fail(
                    "Invalid rate limit format. Must specify upload_rate and download_rate",
                )));
            };
            if number < 0.0 {
                return Ok(Json(fail(format!("{key} must be a positive number"))));
            }
        }
    }

    let configuration = text(job, "Configuration");
    let peer_id = text(job, "Peer");
    if configuration.is_empty() || peer_id.is_empty() {
        return Ok(Json(fail("Please specify peer and configuration")));
    }
    let Some(config) = state.configuration(&configuration) else {
        return Ok(Json(fail("Configuration does not exist")));
    };
    if !config
        .peers
        .iter()
        .chain(config.restricted_peers.iter())
        .any(|peer| peer.id == peer_id)
    {
        return Ok(Json(fail("Peer does not exist")));
    }

    let table = records::jobs_table();
    let raw_id = text(job, "JobID");
    let existing = if raw_id.len() > 10 || raw_id.is_empty() {
        None
    } else {
        state.store.get(&table, &raw_id).await?
    };
    let job_id = match (existing.is_some(), raw_id.len() > 10 || raw_id.is_empty()) {
        (true, _) => raw_id,
        (false, true) => Uuid::new_v4().to_string()[..8].to_string(),
        (false, false) => raw_id,
    };
    let creation = if existing.is_some() {
        text(job, "CreationDate")
    } else {
        Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    };
    let mut record = Map::new();
    record.insert("id".into(), json!(job_id));
    record.insert("JobID".into(), json!(job_id));
    record.insert("Configuration".into(), json!(configuration));
    record.insert("Peer".into(), json!(peer_id));
    record.insert("Field".into(), json!(field));
    record.insert("Operator".into(), json!(operator));
    record.insert("Value".into(), json!(value));
    record.insert("CreationDate".into(), json!(creation));
    record.insert(
        "ExpireDate".into(),
        job.get("ExpireDate").cloned().unwrap_or(Value::Null),
    );
    record.insert("Action".into(), json!(action));
    if existing.is_some() {
        state.store.update(&table, &job_id, &record).await?;
    } else {
        state.store.insert(&table, &record).await?;
    }
    write_job_log(
        &state,
        &job_id,
        true,
        if existing.is_some() {
            format!("Job updated: if {field} {operator} {value} then {action}")
        } else {
            format!("Job created: if {field} {operator} {value} then {action}")
        },
    )
    .await?;
    Ok(Json(ok(Value::Array(Vec::new()))))
}

async fn write_job_log(
    state: &AppState,
    job_id: &str,
    status: bool,
    message: String,
) -> Result<(), ApiError> {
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
    state
        .store
        .insert(&records::job_logs_table(), &record)
        .await?;
    Ok(())
}

pub async fn delete_peer_schedule_job(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let Some(job) = body.get("Job").and_then(Value::as_object) else {
        return Ok(Json(fail("Please specify job")));
    };
    let configuration = text(job, "Configuration");
    let peer_id = text(job, "Peer");
    if configuration.is_empty() || peer_id.is_empty() {
        return Ok(Json(fail("Please specify peer and configuration")));
    }
    let Some(config) = state.configuration(&configuration) else {
        return Ok(Json(fail("Configuration does not exist")));
    };
    if !config
        .peers
        .iter()
        .chain(config.restricted_peers.iter())
        .any(|peer| peer.id == peer_id)
    {
        return Ok(Json(fail("Peer does not exist")));
    }
    let job_id = text(job, "JobID");
    if job_id.is_empty() {
        return Ok(Json(fail("Job does not exist")));
    }
    let table = records::jobs_table();
    if state.store.get(&table, &job_id).await?.is_none() {
        return Ok(Json(fail("Job does not exist")));
    }
    write_job_log(&state, &job_id, true, "Job deleted by user".to_string()).await?;
    state.store.delete(&table, &job_id).await?;
    Ok(Json(ok(Value::Array(Vec::new()))))
}

pub async fn get_job_logs(
    _user: AuthUser,
    State(state): State<Arc<AppState>>,
    Path(config_name): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if state.configuration(&config_name).is_none() {
        return Ok(Json(fail("Configuration does not exist")));
    }
    let all = query
        .get("requestAll")
        .map(|value| value == "true")
        .unwrap_or(false);
    let jobs = state.store.list(&records::jobs_table()).await?;
    let job_ids = jobs
        .iter()
        .filter(|job| {
            job.get("Configuration").and_then(Value::as_str) == Some(config_name.as_str())
        })
        .filter_map(|job| {
            job.get("JobID")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect::<std::collections::HashSet<_>>();
    let mut logs = state
        .store
        .list(&records::job_logs_table())
        .await?
        .into_iter()
        .filter(|log| {
            log.get("JobID")
                .and_then(Value::as_str)
                .map(|id| job_ids.contains(id))
                .unwrap_or(false)
        })
        .map(|record| {
            json!({
                "LogID": record.get("LogID").cloned().unwrap_or(Value::Null),
                "JobID": record.get("JobID").cloned().unwrap_or(Value::Null),
                "LogDate": record.get("LogDate").cloned().unwrap_or(Value::Null),
                "Status": record.get("Status").cloned().unwrap_or(Value::Bool(true)),
                "Message": record.get("Message").cloned().unwrap_or(Value::Null),
            })
        })
        .collect::<Vec<_>>();
    logs.sort_by(|left, right| {
        let left = left
            .get("LogDate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let right = right
            .get("LogDate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        right.cmp(left)
    });
    if !all {
        logs.truncate(100);
    }
    Ok(Json(ok(Value::Array(logs))))
}

/// Evaluate whether a job should run now. Used by the background scheduler.
pub fn should_run(job: &Map<String, Value>, now: NaiveDateTime) -> bool {
    let field = job.get("Field").and_then(Value::as_str).unwrap_or_default();
    let operator = job
        .get("Operator")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let value = job.get("Value").and_then(Value::as_str).unwrap_or_default();
    match field {
        "date" => {
            let Ok(expire) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S") else {
                return false;
            };
            match operator {
                "eq" => now >= expire && now < expire + Duration::seconds(60),
                "lgt" => now > expire,
                "lst" => now < expire,
                "neq" => now != expire,
                _ => false,
            }
        }
        "weekly" => value.split(',').any(|schedule| {
            let Some((start, end)) = schedule.trim().split_once('-') else {
                return false;
            };
            let Some((day, hour)) = start.split_once(':') else {
                return false;
            };
            let (Ok(day), Ok(start_hour)) = (day.trim().parse::<u32>(), hour.trim().parse::<u32>())
            else {
                return false;
            };
            let Ok(end_hour) = end
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .parse::<u32>()
            else {
                return false;
            };
            let weekday = now.format("%u").to_string().parse::<u32>().unwrap_or(1) - 1;
            weekday == day
                && now.format("%H").to_string().parse::<u32>().unwrap_or(99) == start_hour
                && end_hour > start_hour
        }),
        _ => false,
    }
}

#[allow(dead_code)]
fn _record_to_job_unused(record: &Map<String, Value>) -> Value {
    record_to_job(record)
}
