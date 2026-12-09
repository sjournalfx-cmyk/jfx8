#![forbid(unsafe_code)]
//! Mock-backed `vps-manager` server for `rust/parity_vps.sh`.
//!
//! Serves the real Axum router with [`vps_manager::mock`] bridge/runner
//! scripts (identical fixtures to the Python TestClient side). Binds
//! `HOST:PORT` from the environment (defaults `127.0.0.1:18099`); all other
//! config (`VPS_API_KEY`, …) comes from the environment like the real
//! binary. Never used in production.

use std::sync::Arc;

use vps_manager::config::Config;
use vps_manager::mock::{MockBridge, MockRunner};

#[tokio::main]
async fn main() {
    let mut config = Config::from_env();
    if std::env::var("PORT").is_err() {
        config.port = "18099".to_string();
    }
    let bridge = Arc::new(MockBridge::new());
    let runner = Arc::new(MockRunner::new());
    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));
    eprintln!("[vps-manager-mock] listening on {addr}");
    axum::serve(listener, vps_manager::app(config, bridge, runner))
        .await
        .unwrap_or_else(|err| panic!("server error: {err}"));
}
