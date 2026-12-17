//! Per-user rate limiting (`api/_lib/rateLimit.ts`).
//!
//! Primary path: Supabase RPC `consume_proxy_rate_limit`. When Supabase is
//! unreachable the limiter **fails open** to a per-process sliding window
//! (degraded mode), exactly like the TS `localAllow` guard, so a Supabase
//! blip does not 503 every user. The local map is capped at 2000 keys with
//! oldest-key eviction, mirroring `LOCAL_MAP_MAX_KEYS`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::upstream::Upstream;

/// One row of the `consume_proxy_rate_limit` RPC result.
#[derive(Debug, Clone, Default)]
pub struct RpcRateLimit {
    /// Whether the request is allowed.
    pub allowed: bool,
    /// Seconds until the caller may retry.
    pub retry_after_seconds: i64,
}

/// Outcome of a rate-limit check.
#[derive(Debug, Clone)]
pub struct RateLimitResult {
    /// Whether the request may proceed.
    pub allowed: bool,
    /// Milliseconds until retry (when denied).
    pub retry_after_ms: i64,
    /// Limiter unavailable (invalid arguments / misconfiguration).
    pub unavailable: bool,
    /// Served by the degraded local guard.
    pub degraded: bool,
}

impl RateLimitResult {
    fn allowed_ok(degraded: bool) -> Self {
        Self {
            allowed: true,
            retry_after_ms: 0,
            unavailable: false,
            degraded,
        }
    }
    fn denied(retry_after_ms: i64, degraded: bool) -> Self {
        Self {
            allowed: false,
            retry_after_ms,
            unavailable: false,
            degraded,
        }
    }
}

const LOCAL_MAP_MAX_KEYS: usize = 2000;

/// Process-local degraded limiter state.
#[derive(Default)]
pub struct LocalLimiter {
    hits: Mutex<HashMap<String, Vec<i64>>>,
}

impl LocalLimiter {
    /// New empty limiter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn local_allow(&self, key: &str, limit: i64, window_ms: i64, now_ms: i64) -> RateLimitResult {
        let mut map = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        let recent: Vec<i64> = map
            .get(key)
            .map(|v| {
                v.iter()
                    .copied()
                    .filter(|t| now_ms - t < window_ms)
                    .collect()
            })
            .unwrap_or_default();
        if (recent.len() as i64) >= limit {
            let retry = (recent.first().copied().unwrap_or(now_ms) + window_ms - now_ms).max(0);
            map.insert(key.to_string(), recent);
            return RateLimitResult::denied(retry, true);
        }
        let mut recent = recent;
        recent.push(now_ms);
        map.insert(key.to_string(), recent);
        if map.len() > LOCAL_MAP_MAX_KEYS {
            if let Some(oldest) = map.keys().next().cloned() {
                map.remove(&oldest);
            }
        }
        RateLimitResult::allowed_ok(true)
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Check (and consume) quota for `key`. Mirrors TS `rateLimit(key, limit, windowMs)`.
pub async fn rate_limit<U: Upstream + ?Sized>(
    upstream: &U,
    config: &Config,
    local: &LocalLimiter,
    key: &str,
    limit: i64,
    window_ms: i64,
) -> RateLimitResult {
    if limit < 1 || window_ms < 1 {
        return RateLimitResult {
            allowed: false,
            retry_after_ms: 0,
            unavailable: true,
            degraded: false,
        };
    }
    if !config.service_configured() {
        return local.local_allow(key, limit, window_ms, now_ms());
    }
    let window_seconds = ((window_ms + 999) / 1000).max(1);
    match upstream
        .rpc_consume_rate_limit(key, limit, window_seconds)
        .await
    {
        Ok(Some(row)) => {
            if row.allowed {
                RateLimitResult::allowed_ok(false)
            } else {
                RateLimitResult::denied((row.retry_after_seconds * 1000).max(0), false)
            }
        }
        _ => local.local_allow(key, limit, window_ms, now_ms()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_window_denies_after_limit() {
        let limiter = LocalLimiter::new();
        assert!(limiter.local_allow("k", 2, 60_000, 1_000).allowed);
        assert!(limiter.local_allow("k", 2, 60_000, 1_001).allowed);
        let denied = limiter.local_allow("k", 2, 60_000, 1_002);
        assert!(!denied.allowed);
        assert!(denied.degraded);
        assert!(denied.retry_after_ms > 0);
    }

    #[test]
    fn local_window_expires_old_hits() {
        let limiter = LocalLimiter::new();
        assert!(limiter.local_allow("k", 1, 1_000, 0).allowed);
        assert!(!limiter.local_allow("k", 1, 1_000, 500).allowed);
        assert!(limiter.local_allow("k", 1, 1_000, 1_500).allowed);
    }
}
