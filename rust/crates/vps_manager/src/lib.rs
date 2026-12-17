#![forbid(unsafe_code)]
//! Safe Rust port of `vps-manager-main.py` (JournalFX MT5 Bridge Manager).
//!
//! An Axum server with the same routes, `X-API-Key` auth, CORS behaviour,
//! JSON shapes, and status codes as the FastAPI original (see
//! `migration/phase3-blueprint.md`):
//!
//! * `GET /health` — public bridge health probe (`degraded` on any failure)
//! * `GET /api/broker/diagnostics` — host/process/service diagnostics
//! * `GET /api/mt5/account|positions|history|rates|tick` — bridge proxies
//! * `POST /api/mt5/order|close` — bridge order proxies
//! * `POST /api/broker/credentials|sync`, `GET /api/broker/status/{user}`,
//!   `POST /api/broker/disconnect/{user}` — per-user broker state + edge sync
//! * `POST /api/mt5/sync` — legacy endpoint (always refuses, as in Python)
//!
//! All network access goes through the [`bridge::BridgeClient`] trait and
//! all host commands through the [`runner::CommandRunner`] trait (argv
//! whitelist, no shell); tests inject the recording mocks in [`mock`], so
//! no test spawns a process or touches the network. Configuration comes
//! only from environment variables ([`config::Config`], same names as the
//! Python app).
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//! use vps_manager::bridge::ReqwestBridge;
//! use vps_manager::config::Config;
//! use vps_manager::runner::SystemCommandRunner;
//!
//! let config = Config::from_env();
//! let bridge = Arc::new(ReqwestBridge::new(&config));
//! let runner = Arc::new(SystemCommandRunner::new());
//! let _router = vps_manager::app(config, bridge, runner);
//! ```

pub mod auth;
pub mod bridge;
pub mod config;
pub mod cors;
pub mod error;
pub mod handlers_broker;
pub mod handlers_health;
pub mod handlers_mt5;
pub mod mock;
pub mod runner;
pub mod state;
pub mod system;
pub mod validate;
pub mod validate_url;

pub use bridge::{BridgeClient, ReqwestBridge, SharedBridge};
pub use config::Config;
pub use runner::{CommandRunner, SharedRunner, SystemCommandRunner};
pub use state::AppState;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;

use crate::error::ApiError;

/// Trailing-slash fallback: Starlette redirects `/health/` → `/health`
/// with a 307 (preserving the query string) and an absolute `Location`
/// built from the request host; everything else is the FastAPI
/// `404 {"detail":"Not Found"}` shape. Without a `Host` header the
/// location stays relative.
async fn fallback(req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path.len() > 1 && path.ends_with('/') {
        let trimmed = path.trim_end_matches('/');
        let suffix = match req.uri().query() {
            Some(query) => format!("?{query}"),
            None => String::new(),
        };
        let location = match req.headers().get(axum::http::header::HOST) {
            Some(host) if host.to_str().is_ok_and(|h| !h.is_empty()) => {
                let host = host.to_str().unwrap_or_default();
                format!("http://{host}{trimmed}{suffix}")
            }
            _ => format!("{trimmed}{suffix}"),
        };
        return (
            StatusCode::TEMPORARY_REDIRECT,
            [(axum::http::header::LOCATION, location)],
        )
            .into_response();
    }
    ApiError::not_found().into_response()
}

/// Build the application router from config + bridge + runner.
///
/// `GET /health` is public; every other route sits behind the `X-API-Key`
/// auth middleware (evaluated before validation, like FastAPI's security
/// dependency). CORS is the outermost layer, like Starlette's.
pub fn app(config: Config, bridge: SharedBridge, runner: SharedRunner) -> Router {
    let state = AppState::new(config, bridge, runner);
    let protected = Router::new()
        .route("/api/broker/diagnostics", any(handlers_health::diagnostics))
        .route("/api/mt5/account", any(handlers_mt5::get_account))
        .route("/api/mt5/positions", any(handlers_mt5::get_positions))
        .route("/api/mt5/history/{symbol}", any(handlers_mt5::get_history))
        .route("/api/mt5/rates/{symbol}", any(handlers_mt5::get_rates))
        .route("/api/mt5/tick/{symbol}", any(handlers_mt5::get_tick))
        .route("/api/mt5/order", any(handlers_mt5::place_order))
        .route("/api/mt5/close", any(handlers_mt5::close_position))
        .route("/api/mt5/sync", any(handlers_mt5::legacy_sync))
        .route(
            "/api/broker/credentials",
            any(handlers_broker::store_credentials),
        )
        .route("/api/broker/sync", any(handlers_broker::broker_sync))
        .route(
            "/api/broker/status/{user_id}",
            any(handlers_broker::broker_status),
        )
        .route(
            "/api/broker/disconnect/{user_id}",
            any(handlers_broker::broker_disconnect),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::auth_middleware,
        ));
    Router::new()
        .route("/health", any(handlers_health::health))
        .merge(protected)
        .fallback(fallback)
        .with_state(state)
        .layer(middleware::from_fn(cors::cors_middleware))
}
