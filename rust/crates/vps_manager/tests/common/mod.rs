#![allow(dead_code)]
//! Shared helpers for the vps-manager integration tests.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;
use vps_manager::config::Config;
use vps_manager::mock::{MockBridge, MockRunner};
use vps_manager::SharedBridge;

pub const KEY: &str = "test-key";

pub struct Fixture {
    pub app: axum::Router,
    pub bridge: Arc<MockBridge>,
    pub runner: Arc<MockRunner>,
}

pub fn fixture() -> Fixture {
    let bridge = Arc::new(MockBridge::new());
    let runner = Arc::new(MockRunner::new());
    let config = Config {
        vps_api_key: KEY.to_string(),
        supabase_url: "https://sb.example".to_string(),
        ..Config::default()
    };
    Fixture {
        app: vps_manager::app(config, bridge.clone() as SharedBridge, runner.clone()),
        bridge,
        runner,
    }
}

pub fn request(method: &str, uri: &str, key: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(key) = key {
        builder = builder.header("x-api-key", key);
    }
    builder
        .body(match &body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .expect("request builds")
}

pub async fn call(app: &axum::Router, req: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let resp = app.clone().oneshot(req).await.expect("router responds");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body reads");
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

pub fn json_body(text: &str) -> Value {
    serde_json::from_str(text).expect("json body")
}

pub fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}
