#![allow(clippy::field_reassign_with_default)]
//! Route-level tests (`tower::ServiceExt::oneshot`) with a mocked upstream.
//!
//! Covers, per endpoint: auth required/denied, rate limit, bad input, and
//! the happy path. No network is touched; `MockUpstream` supplies every
//! response.
//!
//! Mock fixtures are built with `MockConfig::default()` + field assignment
//! below; that pattern is intentional (each test overrides one knob).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use jfx_api::mock::{MockConfig, MockUpstream};
use jfx_api::ratelimit::RpcRateLimit;
use jfx_api::upstream::UpstreamResponse;
use jfx_api::Config;
use serde_json::{json, Value};
use tower::ServiceExt;

fn test_config() -> Config {
    Config {
        supabase_url: "https://example.supabase.co".to_string(),
        supabase_anon_key: "anon".to_string(),
        supabase_service_role_key: "service".to_string(),
        finnhub_api_key: "finnhub-key".to_string(),
        fmp_api_key: "fmp-key".to_string(),
        nvidia_api_key: "nvidia-key".to_string(),
        openai_api_key: "openai-key".to_string(),
        opencode_zen_api_key: "zen-key".to_string(),
        ctrader_client_id: "client-id".to_string(),
        ctrader_client_secret: "client-secret".to_string(),
        ctrader_service_account_id: "4242".to_string(),
        ctrader_service_refresh_token: "env-refresh".to_string(),
        cron_secret: "cron-secret".to_string(),
        harvest_secret: "harvest-secret".to_string(),
        ..Config::default()
    }
}

fn app_with(mock: MockConfig) -> axum::Router {
    jfx_api::app(test_config(), Arc::new(MockUpstream::with_config(mock)))
}

fn auth_request(method: Method, uri: &str, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", "Bearer good-token");
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    builder.body(body).expect("request")
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn candles_requires_params_and_serves_series() {
    let app = app_with(MockConfig::default());
    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/candles")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let body = body_json(bad).await;
    assert_eq!(body["error"], "symbol and timeframe are required");

    let ok = app
        .oneshot(auth_request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=H1",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.headers()["Cache-Control"], "public, max-age=60");
    let body = body_json(ok).await;
    assert_eq!(body["symbol"], "EURUSD");
    assert_eq!(body["bars"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn candles_404_when_unharvested_and_since_filters() {
    let mut cfg = MockConfig::default();
    cfg.candle_series = None;
    let missing = app_with(cfg)
        .oneshot(auth_request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=H1",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let since = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=H1&since=1700000000",
            None,
        ))
        .await
        .unwrap();
    let body = body_json(since).await;
    assert_eq!(body["bars"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn harvest_requires_secret_and_reports_outcome() {
    let app = app_with(MockConfig::default());
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/candles/harvest")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/candles/harvest")
                .header("x-harvest-secret", "harvest-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["processed"], 3);
}

#[tokio::test]
async fn harvest_missing_service_config_returns_503_not_500() {
    let mut config = test_config();
    config.ctrader_service_account_id = String::new();
    config.ctrader_service_refresh_token = String::new();
    let app = jfx_api::app(
        config,
        Arc::new(MockUpstream::with_config(MockConfig::default())),
    );
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/candles/harvest")
                .header("x-harvest-secret", "harvest-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = body_json(resp).await;
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("CTRADER_SERVICE_ACCOUNT_ID"),
        "{body}"
    );
}

#[tokio::test]
async fn economic_calendar_normalizes_and_filters() {
    let app = app_with(MockConfig::default());
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/economic-calendar?from=2026-12-01&to=2026-12-31")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["source"], "ForexFactory CDN");
    let data = body["data"].as_array().expect("data array");
    assert_eq!(data.len(), 1);
    assert_eq!(data[0]["event"], "CPI m/m");
    assert_eq!(data[0]["impact"], "high");
}

#[tokio::test]
async fn finnhub_auth_rate_limit_unknown_and_symbol_gates() {
    // No Authorization → 401.
    let no_auth = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/finnhub/market-news")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    // RPC rate-limited → 429 + Retry-After.
    let mut denied_cfg = MockConfig::default();
    denied_cfg.rpc_rate_limit = Some(RpcRateLimit {
        allowed: false,
        retry_after_seconds: 30,
    });
    let limited = app_with(denied_cfg)
        .oneshot(auth_request(Method::GET, "/api/finnhub/market-news", None))
        .await
        .unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers()["Retry-After"], "30");

    // Unknown route → 404; symbol-required without symbol → 400.
    let app = app_with(MockConfig::default());
    let unknown = app
        .clone()
        .oneshot(auth_request(Method::GET, "/api/finnhub/nope", None))
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let no_symbol = app
        .clone()
        .oneshot(auth_request(Method::GET, "/api/finnhub/company-news", None))
        .await
        .unwrap();
    assert_eq!(no_symbol.status(), StatusCode::BAD_REQUEST);

    // Bare path (TS `[[route]]` with no slug) → 404 `undefined` after
    // auth; without auth → 401 (gates run before the route lookup).
    let bare = app
        .clone()
        .oneshot(auth_request(Method::GET, "/api/finnhub", None))
        .await
        .unwrap();
    assert_eq!(bare.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        body_json(bare).await["error"],
        "Unknown Finnhub route: undefined"
    );
    let bare_no_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/finnhub")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bare_no_auth.status(), StatusCode::UNAUTHORIZED);

    // Multi-segment slug: first segment wins (TS `getSingle`).
    let multi = app
        .oneshot(auth_request(
            Method::GET,
            "/api/finnhub/market-news/extra?category=general",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(multi.status(), StatusCode::OK);

    // Happy path.
    let ok = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::GET,
            "/api/finnhub/market-news?category=general",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["data"]["ok"], true);
}

#[tokio::test]
async fn fmp_auth_and_happy_path() {
    let no_auth = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/fmp/quote?symbol=AAPL")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    let ok = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::GET,
            "/api/fmp/quote?symbol=AAPL",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);

    let no_symbol = app_with(MockConfig::default())
        .oneshot(auth_request(Method::GET, "/api/fmp/quote", None))
        .await
        .unwrap();
    assert_eq!(no_symbol.status(), StatusCode::BAD_REQUEST);

    // Bare path (TS `[[route]]` with no slug) → 404 `undefined` after auth.
    let bare = app_with(MockConfig::default())
        .oneshot(auth_request(Method::GET, "/api/fmp", None))
        .await
        .unwrap();
    assert_eq!(bare.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        body_json(bare).await["error"],
        "Unknown FMP route: undefined"
    );

    // Multi-segment slug: first segment wins (TS `getSingle`).
    let multi = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::GET,
            "/api/fmp/quote/extra?symbol=AAPL",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(multi.status(), StatusCode::OK);
}

#[tokio::test]
async fn nvidia_auth_clamp_rate_limit_and_happy_path() {
    // Unauthenticated → 401 with code.
    let no_auth = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/nvidia")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"model":"m","messages":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);
    let body = body_json(no_auth).await;
    assert_eq!(body["code"], "auth_required");

    // Happy path (upstream bytes pass through).
    let ok = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::POST,
            "/api/nvidia",
            Some(json!({"model": "m", "max_tokens": 99999})),
        ))
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["choices"], json!([]));

    // Rate limited → 429.
    let mut limited_cfg = MockConfig::default();
    limited_cfg.rpc_rate_limit = Some(RpcRateLimit {
        allowed: false,
        retry_after_seconds: 5,
    });
    let limited = app_with(limited_cfg)
        .oneshot(auth_request(
            Method::POST,
            "/api/nvidia",
            Some(json!({"model": "m"})),
        ))
        .await
        .unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);

    // Oversized body → 413.
    let big = "x".repeat(600 * 1024);
    let too_big = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/nvidia")
                .header("authorization", "Bearer good-token")
                .header("content-type", "application/json")
                .header("content-length", big.len().to_string())
                .body(Body::from(big))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn nvidia_zen_mode_remaps_free_models() {
    let mut cfg = MockConfig::default();
    cfg.post_response = UpstreamResponse {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: br#"{"via":"nvidia"}"#.to_vec(),
    };
    let resp = app_with(cfg)
        .oneshot(auth_request(
            Method::POST,
            "/api/nvidia",
            Some(json!({"zen": true, "model": "big-pickle", "messages": []})),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["via"], "nvidia");
}

#[tokio::test]
async fn health_reports_rust_engine() {
    let resp = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["engine"], "rust");
    assert!(
        body["version"].is_string(),
        "version must be a string: {body}"
    );
}
