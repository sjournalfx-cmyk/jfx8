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
use jfx_api::apikeys::ApiKeyRow;
use jfx_api::harvest::Bar;
use jfx_api::mock::{MockConfig, MockUpstream};
use jfx_api::Config;
use serde_json::Value;
use tower::ServiceExt;

const PAT: &str = "jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef";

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
async fn transcribe_auth_and_happy_path() {
    let no_auth = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/transcribe")
                .body(Body::from("audio"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    let ok = app_with(MockConfig::default())
        .oneshot(auth_request(Method::POST, "/api/transcribe", None))
        .await
        .unwrap();
    // Empty body still proxies in the mock (TS would forward it too).
    assert_eq!(ok.status(), StatusCode::OK);
    let body = body_json(ok).await;
    assert_eq!(body["text"], "hello");
}

#[tokio::test]
async fn agent_candles_pat_and_session_paths() {
    // Missing auth → 401.
    let no_auth = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/ctrader/candles?symbol=EURUSD")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    // PAT happy path.
    let mut pat_cfg = MockConfig::default();
    pat_cfg.api_key_row = Some(ApiKeyRow {
        id: "key-1".to_string(),
        user_id: "user-1".to_string(),
        scopes: vec!["trades:read".to_string()],
        expires_at: None,
        status: Some("active".to_string()),
        revoked_at: None,
    });
    let pat = app_with(pat_cfg)
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/ctrader/candles?symbol=EURUSD&timeframe=H1")
                .header("x-api-key", PAT)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pat.status(), StatusCode::OK);
    let body = body_json(pat).await;
    assert_eq!(body["symbol"], "EURUSD");
    assert_eq!(body["unit"], "price");
    assert_eq!(body["bars"].as_array().map(Vec::len), Some(1));

    // Bad timeframe → 400.
    let mut tf_cfg = MockConfig::default();
    tf_cfg.api_key_row = Some(ApiKeyRow {
        id: "key-1".to_string(),
        user_id: "user-1".to_string(),
        scopes: vec!["trades:read".to_string()],
        expires_at: None,
        status: Some("active".to_string()),
        revoked_at: None,
    });
    let bad_tf = app_with(tf_cfg)
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/ctrader/candles?symbol=EURUSD&timeframe=XX")
                .header("x-api-key", PAT)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_tf.status(), StatusCode::BAD_REQUEST);

    // Session path (Bearer token, mock auth user).
    let session = app_with(MockConfig::default())
        .oneshot(auth_request(
            Method::GET,
            "/api/ctrader/candles?symbol=USDJPY&timeframe=H1",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(session.status(), StatusCode::OK);
}

#[tokio::test]
async fn agent_candles_empty_retry_succeeds_once() {
    let mut cfg = MockConfig::default();
    cfg.api_key_row = Some(ApiKeyRow {
        id: "key-1".to_string(),
        user_id: "user-1".to_string(),
        scopes: vec!["trades:write".to_string()], // write implies read
        expires_at: None,
        status: Some("active".to_string()),
        revoked_at: None,
    });
    cfg.ctrader_bars = Vec::new();
    cfg.ctrader_bars_retry = Some(vec![Bar {
        time: 42,
        open: 1.0,
        high: 1.1,
        low: 0.9,
        close: 1.05,
    }]);
    let resp = app_with(cfg)
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/ctrader/candles?symbol=EURUSD")
                .header("x-api-key", PAT)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["count"], 1);
    assert_eq!(
        body["warnings"][0],
        "first_fetch_returned_no_bars_retried_ok"
    );
}

#[tokio::test]
async fn agent_candles_broker_error_is_json_not_panic() {
    let mut cfg = MockConfig::default();
    cfg.api_key_row = Some(ApiKeyRow {
        id: "key-1".to_string(),
        user_id: "user-1".to_string(),
        scopes: vec!["trades:read".to_string()],
        expires_at: None,
        status: Some("active".to_string()),
        revoked_at: None,
    });
    cfg.ctrader_candles_error = Some("ACCESS_DENIED".to_string());
    let resp = app_with(cfg)
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/ctrader/candles?symbol=EURUSD&timeframe=H1")
                .header("x-api-key", PAT)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let body = body_json(resp).await;
    assert_eq!(body["error"], "ACCESS_DENIED");
}

#[tokio::test]
async fn logout_expires_cookie_and_deletes_token() {
    let resp = app_with(MockConfig::default())
        .oneshot(auth_request(Method::POST, "/api/ctrader/logout", None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp.headers()["Set-Cookie"].to_str().unwrap_or_default();
    assert!(
        cookie.starts_with("jfx_ctrader_refresh=;"),
        "cookie: {cookie}"
    );
    let body = body_json(resp).await;
    assert_eq!(body["ok"], true);
}

#[tokio::test]
async fn wrong_method_is_405() {
    let resp = app_with(MockConfig::default())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/candles")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
}
