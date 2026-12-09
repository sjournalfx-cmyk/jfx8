#![forbid(unsafe_code)]
//! Vercel catch-all Rust function: `api/rs/[...path].rs`.
//!
//! One serverless function owns every `/api/rs/*` request. `vercel.json`
//! rewrites the public paths the app already calls (`/api/candles`,
//! `/api/ctrader/*`, `/api/finnhub/*`, …) onto this function, preserving
//! the suffix (`/api/candles` → `/api/rs/candles`), so the frontend
//! needs no change. The TS entry files those rewrites replaced were
//! deleted on this branch (see `rust/VERCEL.md`); `api/_lib/*` stays
//! for the Vite dev middleware and tests.
//!
//! All routing/business logic is reused verbatim from `jfx_api::app`;
//! this file only (1) builds the router from environment config (same
//! variable names as the TS API, read once per cold start), (2) strips
//! the `/api/rs` mount prefix so the shared `/api/...` routes match,
//! and (3) hands the router to `vercel_runtime`'s Axum adapter — no
//! port listener, no background loops (candle harvest runs per
//! request via `GET|POST /api/candles/harvest`, driven by the Vercel
//! cron in `vercel.json`).

use std::sync::Arc;

use axum::http::{Request, Uri};
use axum::middleware;
use tower::ServiceBuilder;
use vercel_runtime::axum::VercelLayer;
use vercel_runtime::Error;

/// Strip the `/api/rs` mount prefix so rewritten requests
/// (`/api/rs/candles` → `/api/candles`, `/api/rs/health` →
/// `/api/health`) match the shared `jfx_api` router. Requests that
/// already carry the public path (direct calls, local smoke tests)
/// pass through unchanged. `/api/rsx` is not a prefix match.
async fn normalize_request(mut req: Request<axum::body::Body>) -> Request<axum::body::Body> {
    let uri = req.uri().clone();
    if let Some(normalized) = strip_mount_prefix(&uri) {
        *req.uri_mut() = normalized;
    }
    req
}

fn strip_mount_prefix(uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    let rest = path.strip_prefix("/api/rs")?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    let new_path_owned;
    let new_path = if rest.is_empty() {
        "/api"
    } else {
        new_path_owned = format!("/api{rest}");
        &new_path_owned
    };
    let target = match uri.query() {
        Some(query) => format!("{new_path}?{query}"),
        None => new_path.to_string(),
    };
    target.parse().ok()
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let config = jfx_api::Config::from_env();
    let upstream: jfx_api::SharedUpstream = Arc::new(jfx_api::ReqwestUpstream::new(
        &config.supabase_url.clone(),
        &config.supabase_anon_key.clone(),
        &config.supabase_service_role_key.clone(),
    ));
    let router = jfx_api::app(config, upstream);
    let app = ServiceBuilder::new()
        .layer(VercelLayer::new())
        .layer(middleware::map_request(normalize_request))
        .service(router);
    vercel_runtime::run(app).await
}

#[cfg(test)]
mod tests {
    use super::strip_mount_prefix;

    fn uri(s: &str) -> axum::http::Uri {
        s.parse().expect("uri")
    }

    #[test]
    fn strips_rs_prefix_and_keeps_query() {
        let out = strip_mount_prefix(&uri("/api/rs/candles?symbol=EURUSD&timeframe=H1"))
            .expect("normalized");
        assert_eq!(out.path(), "/api/candles");
        assert_eq!(out.query(), Some("symbol=EURUSD&timeframe=H1"));
    }

    #[test]
    fn bare_rs_maps_to_api_root() {
        let out = strip_mount_prefix(&uri("/api/rs")).expect("normalized");
        assert_eq!(out.path(), "/api");
    }

    #[test]
    fn public_paths_and_lookalikes_pass_through() {
        for p in ["/api/candles", "/api/rsx", "/api/ctrader/trade"] {
            assert!(
                strip_mount_prefix(&uri(p)).is_none(),
                "{p} must pass through"
            );
        }
    }
}
