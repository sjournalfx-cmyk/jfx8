#![forbid(unsafe_code)]
//! `jfx-api` binary: bind `HOST:PORT` and serve the Axum router.
//!
//! Configuration is read from environment variables only (same names as the
//! TypeScript handlers). See `.env.example` for the full list. Run behind a
//! reverse proxy (nginx/Caddy) on a Linux VPS; the browser-facing `Origin`
//! allowlist and path shapes are identical to the Vercel deployment.

use std::sync::Arc;

use jfx_api::upstream::{ReqwestUpstream, SharedUpstream};
use jfx_api::Config;

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let missing = config.missing_required();
    if !missing.is_empty() {
        eprintln!(
            "[jfx-api] warning: missing env vars: {} (auth/DB routes will fail closed)",
            missing.join(", ")
        );
    }
    let upstream: SharedUpstream = Arc::new(ReqwestUpstream::new(
        &config.supabase_url.clone(),
        &config.supabase_anon_key.clone(),
        &config.supabase_service_role_key.clone(),
    ));
    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));
    eprintln!("[jfx-api] listening on {addr}");
    axum::serve(listener, jfx_api::app(config, upstream))
        .await
        .unwrap_or_else(|err| panic!("server error: {err}"));
}
