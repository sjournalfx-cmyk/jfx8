#![forbid(unsafe_code)]
//! Safe Rust port of the JournalFX Phase 2a serverless API.
//!
//! Exposes the same routes, methods, status codes, headers and JSON shapes
//! as the Vercel functions under `api/` (see `migration/phase2a-blueprint.md`):
//!
//! * `GET /api/candles` — shared store read
//! * `GET|POST /api/candles/harvest` — cron trigger (broker tick is Phase 2b)
//! * `GET /api/economic-calendar` — ForexFactory CDN proxy with cache
//! * `GET /api/finnhub/{route}` / `GET /api/fmp/{route}` — authenticated proxies
//! * `POST /api/nvidia` (+ `{zen:true}` Zen mode) — authenticated AI proxy
//! * `POST /api/transcribe` — authenticated Whisper proxy
//! * `GET /api/ctrader/candles` — agent live candles (broker WS is Phase 2b)
//! * `POST /api/ctrader/logout` — cookie expiry + token-row delete
//!
//! All network access goes through the [`upstream::Upstream`] trait; tests
//! inject [`mock::MockUpstream`]. Configuration comes only from environment
//! variablessee [`config::Config`].
//!
//! # Example
//!
//! ```no_run
//! use jfx_api::{app, Config};
//! use jfx_api::upstream::{ReqwestUpstream, SharedUpstream};
//! use std::sync::Arc;
//!
//! let config = Config::from_env();
//! let upstream: SharedUpstream = Arc::new(ReqwestUpstream::new(
//!     &config.supabase_url,
//!     &config.supabase_anon_key,
//!     &config.supabase_service_role_key,
//! ));
//! let _router = app(config, upstream);
//! ```

pub mod apikeys;
pub mod apikeys_audit;
pub mod apikeys_symbols;
pub mod auth;
pub mod config;
pub mod cors;
pub mod error;
pub mod handlers;
pub mod harvest;
pub mod jfxkey;
pub mod mock;
pub mod ratelimit;
pub mod reqwest_upstream;
pub mod state;
pub mod upstream;

pub use config::Config;
pub use reqwest_upstream::ReqwestUpstream;
pub use state::AppState;
pub use upstream::SharedUpstream;

use axum::routing::{get, post};
use axum::Router;

/// Build the application router from config + an upstream implementation.
pub fn app(config: Config, upstream: SharedUpstream) -> Router {
    let state = AppState::new(config, upstream);
    Router::new()
        .route("/api/candles", get(handlers::candles::get_candles))
        .route(
            "/api/candles/harvest",
            get(handlers::candles::harvest).post(handlers::candles::harvest),
        )
        .route(
            "/api/economic-calendar",
            get(handlers::calendar::economic_calendar),
        )
        .route(
            "/api/finnhub/{route}",
            get(handlers::finnhub::finnhub_proxy),
        )
        .route("/api/fmp/{route}", get(handlers::fmp::fmp_proxy))
        .route("/api/nvidia", post(handlers::nvidia::nvidia_proxy))
        .route(
            "/api/transcribe",
            post(handlers::transcribe::transcribe_proxy),
        )
        .route(
            "/api/ctrader/candles",
            get(handlers::agent_candles::agent_candles),
        )
        .route("/api/ctrader/logout", post(handlers::logout::logout))
        .with_state(state)
}
