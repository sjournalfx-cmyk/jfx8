#![forbid(unsafe_code)]
//! `vps-manager` binary: bind `HOST:PORT` and serve the Axum router.
//!
//! Configuration is read from environment variables only (same names as
//! `vps-manager-main.py`; see `.env.example`). Startup mirrors the Python
//! `startup` event message, then logs the bind address.

use std::sync::Arc;

use vps_manager::bridge::ReqwestBridge;
use vps_manager::config::Config;
use vps_manager::runner::SystemCommandRunner;

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    eprintln!(
        "Manager v2 started. MT5 bridge expected at: {}",
        config.mt5_bridge_url
    );
    if config.vps_api_key == "change-me" {
        eprintln!(
            "[vps-manager] warning: VPS_API_KEY is the insecure default ('change-me'); set a real key"
        );
    }
    let bridge = Arc::new(ReqwestBridge::new(&config));
    let runner = Arc::new(SystemCommandRunner::new());
    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));
    eprintln!("[vps-manager] listening on {addr}");
    axum::serve(listener, vps_manager::app(config, bridge, runner))
        .await
        .unwrap_or_else(|err| panic!("server error: {err}"));
}
