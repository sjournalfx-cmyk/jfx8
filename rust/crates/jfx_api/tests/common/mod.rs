//! Shared helpers for the Phase 2b route tests.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request};
use jfx_api::apikeys::ApiKeyRow;
use jfx_api::mock::{MockConfig, MockUpstream};
use jfx_api::mock_broker::{MockBrokerConfig, MockCtraderBroker};
use jfx_api::Config;
use serde_json::Value;

pub const PAT: &str = "jfx_pat_abcdefgh_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub fn test_config() -> Config {
    Config {
        supabase_url: "https://example.supabase.co".to_string(),
        supabase_anon_key: "anon".to_string(),
        supabase_service_role_key: "service".to_string(),
        ctrader_client_id: "client-id".to_string(),
        ctrader_client_secret: "client-secret".to_string(),
        ..Config::default()
    }
}

pub fn make_app(
    mock: MockConfig,
    broker_cfg: MockBrokerConfig,
) -> (axum::Router, Arc<MockUpstream>, MockCtraderBroker) {
    let upstream = Arc::new(MockUpstream::with_config(mock));
    let broker = MockCtraderBroker::with_config(broker_cfg);
    let router =
        jfx_api::app_with_broker(test_config(), Arc::clone(&upstream) as _, broker.shared());
    (router, upstream, broker)
}

pub fn make_app_config(
    config: Config,
    mock: MockConfig,
    broker_cfg: MockBrokerConfig,
) -> (axum::Router, Arc<MockUpstream>, MockCtraderBroker) {
    let upstream = Arc::new(MockUpstream::with_config(mock));
    let broker = MockCtraderBroker::with_config(broker_cfg);
    let router = jfx_api::app_with_broker(config, Arc::clone(&upstream) as _, broker.shared());
    (router, upstream, broker)
}

pub fn request(
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let body = body.map_or_else(Body::empty, |v| {
        Body::from(serde_json::to_vec(&v).expect("json body"))
    });
    builder.body(body).expect("request builds")
}

pub async fn body_json(resp: axum::http::Response<Body>) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body reads");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

pub fn pat_row(scopes: &[&str]) -> MockConfig {
    let mut cfg = MockConfig::default();
    cfg.api_key_row = Some(ApiKeyRow {
        id: "key-1".to_string(),
        user_id: "user-1".to_string(),
        scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        expires_at: None,
        status: Some("active".to_string()),
        revoked_at: None,
    });
    cfg
}
