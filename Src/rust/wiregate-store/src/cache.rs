// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use std::time::Duration;

use redis::aio::ConnectionManager;
use redis::AsyncCommands;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tracing::{debug, warn};

use crate::error::Result;

#[derive(Debug, Clone)]
pub struct CacheConfig {
    pub url: String,
    pub default_ttl: u64,
}

impl CacheConfig {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            default_ttl: 300,
        }
    }
}

/// Optional Redis cache. WireGate must keep working when Redis is disabled or
/// temporarily unavailable, so every operation degrades to a miss.
#[derive(Clone)]
pub struct Cache {
    manager: ConnectionManager,
    default_ttl: u64,
}

impl Cache {
    pub async fn connect(config: &CacheConfig) -> Result<Option<Self>> {
        let client = redis::Client::open(config.url.as_str())?;
        match tokio::time::timeout(Duration::from_secs(5), client.get_connection_manager()).await {
            Ok(Ok(manager)) => Ok(Some(Self {
                manager,
                default_ttl: config.default_ttl.max(1),
            })),
            Ok(Err(err)) => {
                warn!("Redis unavailable, continuing without cache: {err}");
                Ok(None)
            }
            Err(_) => {
                warn!("Redis connection timed out, continuing without cache");
                Ok(None)
            }
        }
    }

    pub async fn get_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let mut manager = self.manager.clone();
        let raw: redis::RedisResult<Option<String>> = manager.get(key).await;
        match raw {
            Ok(Some(raw)) => match serde_json::from_str(&raw) {
                Ok(value) => Some(value),
                Err(err) => {
                    debug!("Ignoring malformed cache entry {key}: {err}");
                    None
                }
            },
            Ok(None) => None,
            Err(err) => {
                debug!("Cache read failed for {key}: {err}");
                None
            }
        }
    }

    pub async fn set_json<T: Serialize>(&self, key: &str, value: &T, ttl: Option<u64>) {
        let mut manager = self.manager.clone();
        let Ok(raw) = serde_json::to_string(value) else {
            return;
        };
        let ttl = ttl.unwrap_or(self.default_ttl);
        let result: redis::RedisResult<()> = manager.set_ex(key, raw, ttl).await;
        if let Err(err) = result {
            debug!("Cache write failed for {key}: {err}");
        }
    }

    pub async fn delete(&self, key: &str) {
        let mut manager = self.manager.clone();
        let result: redis::RedisResult<usize> = manager.del(key).await;
        if let Err(err) = result {
            debug!("Cache delete failed for {key}: {err}");
        }
    }

    pub async fn publish(&self, channel: &str, payload: &str) {
        let mut manager = self.manager.clone();
        let result: redis::RedisResult<usize> = manager.publish(channel, payload).await;
        if let Err(err) = result {
            debug!("Cache publish failed for {channel}: {err}");
        }
    }

    pub async fn ping(&self) -> bool {
        let mut manager = self.manager.clone();
        let result: redis::RedisResult<String> = redis::cmd("PING").query_async(&mut manager).await;
        result.is_ok()
    }
}

/// In-process cache used when Redis is disabled. This keeps the API independent
/// from Redis while still providing the same call shape.
#[derive(Default)]
pub struct MemoryCache {
    entries: tokio::sync::RwLock<
        std::collections::HashMap<String, (String, Option<std::time::Instant>)>,
    >,
}

impl MemoryCache {
    pub async fn get_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let entries = self.entries.read().await;
        let (raw, expires) = entries.get(key)?;
        if expires
            .map(|expiry| expiry <= std::time::Instant::now())
            .unwrap_or(false)
        {
            return None;
        }
        serde_json::from_str(raw).ok()
    }

    pub async fn set_json<T: Serialize>(&self, key: &str, value: &T, ttl: Option<Duration>) {
        let Ok(raw) = serde_json::to_string(value) else {
            return;
        };
        let expires = ttl.map(|ttl| std::time::Instant::now() + ttl);
        self.entries
            .write()
            .await
            .insert(key.to_string(), (raw, expires));
    }

    pub async fn delete(&self, key: &str) {
        self.entries.write().await.remove(key);
    }
}
