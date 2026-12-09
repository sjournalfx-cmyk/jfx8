//! Shared application state.

use std::sync::Arc;

use crate::config::Config;
use crate::ctrader_broker::{ReqwestCtraderBroker, SharedCtraderBroker};
use crate::ratelimit::LocalLimiter;
use crate::upstream::SharedUpstream;

/// In-memory economic-calendar cache: `(normalized events, fetched_at_ms)`.
pub type CalendarCache = Arc<std::sync::Mutex<Option<(Vec<serde_json::Value>, i64)>>>;

/// State injected into every handler.
#[derive(Clone)]
pub struct AppState {
    /// Runtime configuration.
    pub config: Arc<Config>,
    /// Upstream network abstraction.
    pub upstream: SharedUpstream,
    /// cTrader broker abstraction (Phase 2b; mock in tests).
    pub broker: SharedCtraderBroker,
    /// Degraded-mode local rate limiter.
    pub local_limiter: Arc<LocalLimiter>,
    /// Economic-calendar in-memory cache (`Mutex<Option<(events, fetched_ms)>>`).
    pub calendar_cache: CalendarCache,
}

impl AppState {
    /// Build state from parts.
    #[must_use]
    pub fn new(config: Config, upstream: SharedUpstream) -> Self {
        Self::with_broker(config, upstream, Arc::new(ReqwestCtraderBroker::new()))
    }

    /// Build state with an explicit broker implementation (tests/mocks).
    #[must_use]
    pub fn with_broker(
        config: Config,
        upstream: SharedUpstream,
        broker: SharedCtraderBroker,
    ) -> Self {
        Self {
            config: Arc::new(config),
            upstream,
            broker,
            local_limiter: Arc::new(LocalLimiter::new()),
            calendar_cache: Arc::new(std::sync::Mutex::new(None)),
        }
    }
}
