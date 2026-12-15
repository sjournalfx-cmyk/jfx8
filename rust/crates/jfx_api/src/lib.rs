#![forbid(unsafe_code)]
//! Safe Rust port of the JournalFX Phase 2a serverless API.
//!
//! Exposes the same routes, methods, status codes, headers and JSON shapes
//! as the Vercel functions under `api/` (see `migration/phase2a-blueprint.md`):
//!
//! * `GET /api/health` — engine/version probe (Vercel Rust preview check)
//! * `GET /api/candles` — shared store read
//! * `GET|POST /api/candles/harvest` — cron trigger (broker tick is Phase 2b)
//! * `GET /api/economic-calendar` — ForexFactory CDN proxy with cache
//! * `GET /api/finnhub/{route}` / `GET /api/fmp/{route}` — authenticated proxies
//!   (bare `/api/finnhub` / `/api/fmp` keep the TS `[[route]]` 404 shape)
//! * `/api/ctrader/callback` — OAuth redirect → SPA root / native deep link
//! * `POST /api/nvidia` (+ `{zen:true}` Zen mode) — authenticated AI proxy
//! * `POST /api/transcribe` — authenticated Whisper proxy
//! * `GET /api/ctrader/candles` — agent live candles over the real broker WS
//! * `POST /api/ctrader/logout` — cookie expiry + token-row delete
//! * `GET /api/ctrader/exchange` — OAuth code → token pair (Phase 2b)
//! * `POST /api/ctrader/refresh` — lease-guarded token refresh (Phase 2b)
//! * `GET /api/ctrader/accounts` — granted accounts list (Phase 2b)
//! * `/api/ctrader/trade` — broker actions: open/close/modify/cancel,
//!   positions, account summary, spots stream, proxy (Phase 2b, behind
//!   the [`ctrader_broker::CtraderBroker`] trait; mocks in tests)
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
pub mod ctrader;
pub mod ctrader_account_map;
pub mod ctrader_broker;
pub mod ctrader_harvester;
pub mod ctrader_live;
pub mod ctrader_pt;
pub mod ctrader_store;
pub mod ctrader_store_persist;
pub mod ctrader_token;
pub mod ctrader_ws;
pub mod error;
pub mod handlers;
pub mod harvest;
pub mod jfxkey;
pub mod mock;
pub mod mock_broker;
pub mod mock_config;
pub mod ratelimit;
pub mod reqwest_upstream;
pub mod state;
pub mod trading_locks;
pub mod trading_locks_eval;
pub mod trading_locks_portfolio;
pub mod upstream;

pub use config::Config;
pub use ctrader_broker::{BrokerSession, CtraderBroker, ReqwestCtraderBroker, SharedCtraderBroker};
pub use reqwest_upstream::ReqwestUpstream;
pub use state::AppState;
pub use upstream::SharedUpstream;

use axum::routing::{any, get, post};
use axum::Router;

/// Build the application router from config + an upstream implementation.
pub fn app(config: Config, upstream: SharedUpstream) -> Router {
    app_with_broker(
        config,
        upstream,
        std::sync::Arc::new(ReqwestCtraderBroker::new()),
    )
}

/// Build the router with an explicit cTrader broker (tests inject a mock —
/// broker calls must never touch a real account in tests).
pub fn app_with_broker(
    config: Config,
    upstream: SharedUpstream,
    broker: SharedCtraderBroker,
) -> Router {
    let state = AppState::with_broker(config, upstream, broker);
    Router::new()
        .route("/api/health", get(health))
        .route("/api/candles", get(handlers::candles::get_candles))
        .route(
            "/api/candles/harvest",
            get(handlers::candles::harvest).post(handlers::candles::harvest),
        )
        .route(
            "/api/economic-calendar",
            get(handlers::calendar::economic_calendar),
        )
        .route("/api/finnhub", get(handlers::finnhub::finnhub_proxy_bare))
        .route(
            "/api/finnhub/{*route}",
            get(handlers::finnhub::finnhub_proxy),
        )
        .route("/api/fmp", get(handlers::fmp::fmp_proxy_bare))
        .route("/api/fmp/{*route}", get(handlers::fmp::fmp_proxy))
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
        .route(
            "/api/ctrader/exchange",
            any(handlers::ctrader_exchange::exchange),
        )
        .route(
            "/api/ctrader/refresh",
            any(handlers::ctrader_refresh::refresh),
        )
        .route(
            "/api/ctrader/accounts",
            any(handlers::ctrader_accounts::accounts),
        )
        .route("/api/ctrader/trade", any(handlers::ctrader_trade::trade))
        .route(
            "/api/ctrader/callback",
            any(handlers::ctrader_callback::ctrader_callback),
        )
        .route(
            "/api/charts/render",
            get(handlers::charts::charts_render).post(handlers::charts::charts_render),
        )
        .with_state(state)
}

/// Engine probe: `GET /api/health` (rewritten by `vercel.json` to the
/// single-segment Rust function as `/api/rs?__p=/api/health`, which
/// `api/rs.rs` rebuilds back to `/api/health` before routing).
async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "engine": "rust",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}
