#![forbid(unsafe_code)]
//! Vercel Rust function: `api/rs.rs` (single-segment route `/api/rs`).
//!
//! Why single-segment: the previous entrypoint, `api/rs/[...path].rs`,
//! only ever matched ONE segment after `/api/rs/` on `vercel_runtime`
//! 2.4 — `/api/rs/health` worked, but `/api/rs/ctrader/accounts` and
//! `/api/rs/finnhub/market-news` returned a platform 404 and the
//! function was never invoked (seen live on production, 2026-12-10).
//! So every public `/api/...` path is now rewritten by `vercel.json`
//! onto this one single-segment destination, with the original path
//! carried in the `__p` query parameter:
//!
//! ```text
//! /api/ctrader/accounts?x=1
//!   ──rewrite──► /api/rs?__p=/api/ctrader/accounts&x=1
//!   ──this file: rebuild URI──► /api/ctrader/accounts?x=1
//!   ──► jfx_api::app router
//! ```
//!
//! All routing/business logic is reused verbatim from `jfx_api::app`;
//! this file only (1) builds the router from environment config (same
//! variable names as the TS API, read once per cold start), (2)
//! rebuilds the request URI from `__p` (original query string kept,
//! helper param dropped), and (3) hands the router to
//! `vercel_runtime`'s Axum adapter — no port listener, no background
//! loops (candle harvest runs per request via
//! `GET|POST /api/candles/harvest`, driven by the Vercel cron in
//! `vercel.json`). The TS entry files the rewrites replaced were
//! deleted on this branch (see `rust/VERCEL.md`); `api/_lib/*` stays
//! for the Vite dev middleware and tests.

use std::sync::Arc;

use axum::http::{Request, Uri};
use axum::middleware;
use tower::ServiceBuilder;
use vercel_runtime::axum::VercelLayer;
use vercel_runtime::Error;

/// Query parameter the `vercel.json` rewrites use to carry the
/// original public path (`/api/ctrader/accounts`, …) to this
/// single-segment function. No handler uses a param with this name.
const ORIGINAL_PATH_PARAM: &str = "__p";

/// Rebuild the public request URI before routing: a rewritten request
/// (`/api/rs?__p=/api/ctrader/accounts&x=1`) becomes
/// `/api/ctrader/accounts?x=1`. Direct/local invocations without
/// `__p` fall back to stripping the legacy `/api/rs` mount prefix
/// (`/api/rs/health` → `/api/health`); anything else passes through
/// unchanged.
async fn normalize_request(mut req: Request<axum::body::Body>) -> Request<axum::body::Body> {
    let uri = req.uri().clone();
    if let Some(normalized) = rewrite_uri(&uri) {
        *req.uri_mut() = normalized;
    }
    req
}

fn rewrite_uri(uri: &Uri) -> Option<Uri> {
    if let Some(query) = uri.query() {
        if let Some((original_path, remaining_query)) = extract_original_path(query) {
            return rebuild_uri(&original_path, &remaining_query);
        }
    }
    strip_mount_prefix(uri)
}

/// Split a query string into the (first, percent-decoded) `__p` value
/// and every other pair, kept raw and in order. Duplicate `__p`
/// pairs are dropped along with the first.
fn extract_original_path(query: &str) -> Option<(String, String)> {
    let mut original: Option<String> = None;
    let mut remaining: Vec<&str> = Vec::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if key == ORIGINAL_PATH_PARAM {
            if original.is_none() {
                original = Some(percent_decode(value));
            }
        } else {
            remaining.push(pair);
        }
    }
    Some((original?, remaining.join("&")))
}

/// Rebuild `path[?query]` from the decoded `__p` value plus the
/// remaining (raw) query pairs. The `__p` value is accepted only if
/// it is an `/api` path (boundary-checked, so `/apiary/...` is not),
/// and a legacy `/api/rs` mount prefix is stripped so direct
/// `/api/rs/...` calls routed through the rewrite keep working.
fn rebuild_uri(original_path: &str, remaining_query: &str) -> Option<Uri> {
    let (path_part, embedded_query) = match original_path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (original_path, None),
    };
    let path_part = path_part.split('#').next().unwrap_or(path_part);
    let after_api = path_part.strip_prefix("/api")?;
    if !after_api.is_empty() && !after_api.starts_with('/') {
        return None;
    }
    let mut target = strip_rs_mount(path_part);
    let mut query_parts: Vec<&str> = Vec::new();
    if let Some(q) = embedded_query {
        if !q.is_empty() {
            query_parts.push(q);
        }
    }
    if !remaining_query.is_empty() {
        query_parts.push(remaining_query);
    }
    if !query_parts.is_empty() {
        target.push('?');
        target.push_str(&query_parts.join("&"));
    }
    target.parse().ok()
}

/// `/api/rs` → `/api`, `/api/rs/<rest>` → `/api/<rest>`; anything else
/// (including `/api/rsx`) passes through unchanged.
fn strip_rs_mount(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/api/rs") {
        if rest.is_empty() {
            return "/api".to_string();
        }
        if let Some(stripped) = rest.strip_prefix('/') {
            return format!("/api/{stripped}");
        }
    }
    path.to_string()
}

/// Legacy direct-invocation form: strip the `/api/rs` mount prefix so
/// `/api/rs/candles` → `/api/candles` matches the shared `jfx_api`
/// router. Requests that already carry the public path pass through.
fn strip_mount_prefix(uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    let normalized = strip_rs_mount(path);
    if normalized == path {
        return None;
    }
    let target = match uri.query() {
        Some(query) => format!("{normalized}?{query}"),
        None => normalized,
    };
    target.parse().ok()
}

/// Percent-decode only (`+` stays literal: this value is a path, not
/// form data). Invalid `%` escapes are kept literally.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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
    use super::{percent_decode, rewrite_uri};

    fn uri(s: &str) -> axum::http::Uri {
        s.parse().expect("uri")
    }

    fn rewritten(s: &str) -> axum::http::Uri {
        rewrite_uri(&uri(s)).unwrap_or_else(|| panic!("{s} must be rewritten"))
    }

    #[test]
    fn single_segment_path_with_query() {
        let out = rewritten("/api/rs?__p=/api/candles&symbol=EURUSD&timeframe=H1");
        assert_eq!(out.path(), "/api/candles");
        assert_eq!(out.query(), Some("symbol=EURUSD&timeframe=H1"));
    }

    #[test]
    fn nested_path_without_query() {
        let out = rewritten("/api/rs?__p=/api/ctrader/accounts");
        assert_eq!(out.path(), "/api/ctrader/accounts");
        assert_eq!(out.query(), None);
    }

    #[test]
    fn nested_path_with_query_keeps_original_query_string() {
        let out = rewritten("/api/rs?__p=/api/finnhub/market-news&category=general");
        assert_eq!(out.path(), "/api/finnhub/market-news");
        assert_eq!(out.query(), Some("category=general"));
    }

    #[test]
    fn bare_proxy_paths() {
        for p in ["/api/finnhub", "/api/fmp"] {
            let out = rewritten(&format!("/api/rs?__p={p}"));
            assert_eq!(out.path(), p);
            assert_eq!(out.query(), None);
        }
    }

    #[test]
    fn harvest_cron_path() {
        let out = rewritten("/api/rs?__p=/api/candles/harvest");
        assert_eq!(out.path(), "/api/candles/harvest");
    }

    #[test]
    fn helper_param_need_not_be_first_and_order_is_preserved() {
        let out = rewritten("/api/rs?symbol=EURUSD&__p=/api/candles&timeframe=H1");
        assert_eq!(out.path(), "/api/candles");
        assert_eq!(out.query(), Some("symbol=EURUSD&timeframe=H1"));
    }

    #[test]
    fn percent_encoded_original_path() {
        let out = rewritten("/api/rs?__p=%2Fapi%2Fctrader%2Ftrade&action=candles");
        assert_eq!(out.path(), "/api/ctrader/trade");
        assert_eq!(out.query(), Some("action=candles"));
    }

    #[test]
    fn embedded_query_in_original_path_is_recovered() {
        let out = rewritten("/api/rs?__p=/api/candles%3Fsymbol%3DEURUSD&timeframe=H1");
        assert_eq!(out.path(), "/api/candles");
        assert_eq!(out.query(), Some("symbol=EURUSD&timeframe=H1"));
    }

    #[test]
    fn duplicate_helper_param_is_dropped() {
        let out = rewritten("/api/rs?__p=/api/candles&__p=/api/ctrader/trade");
        assert_eq!(out.path(), "/api/candles");
        assert_eq!(out.query(), None);
    }

    #[test]
    fn rs_prefixed_original_path_is_unmounted() {
        let out = rewritten("/api/rs?__p=/api/rs/ctrader/accounts");
        assert_eq!(out.path(), "/api/ctrader/accounts");
        let bare = rewritten("/api/rs?__p=/api/rs");
        assert_eq!(bare.path(), "/api");
    }

    #[test]
    fn bare_function_maps_to_api_root() {
        assert_eq!(rewritten("/api/rs?__p=/api").path(), "/api");
        assert_eq!(rewritten("/api/rs").path(), "/api");
    }

    #[test]
    fn legacy_direct_rs_paths_still_strip() {
        let out = rewritten("/api/rs/health");
        assert_eq!(out.path(), "/api/health");
        let nested = rewritten("/api/rs/ctrader/accounts?x=1");
        assert_eq!(nested.path(), "/api/ctrader/accounts");
        assert_eq!(nested.query(), Some("x=1"));
    }

    #[test]
    fn non_api_original_paths_are_rejected() {
        for s in [
            "/api/rs?__p=/etc/passwd",
            "/api/rs?__p=/apiary/candles",
            "/api/rs?__p=api/candles",
        ] {
            assert!(rewrite_uri(&uri(s)).is_none(), "{s} must not rebuild");
        }
    }

    #[test]
    fn public_paths_and_lookalikes_pass_through() {
        for p in ["/api/candles", "/api/rsx", "/api/ctrader/trade"] {
            assert!(rewrite_uri(&uri(p)).is_none(), "{p} must pass through");
        }
    }

    #[test]
    fn percent_decode_handles_valid_and_invalid_escapes() {
        assert_eq!(percent_decode("%2Fapi%2Fx%20y"), "/api/x y");
        assert_eq!(percent_decode("/api/%zz/%2"), "/api/%zz/%2");
        assert_eq!(percent_decode("/api/a+b"), "/api/a+b");
    }
}
