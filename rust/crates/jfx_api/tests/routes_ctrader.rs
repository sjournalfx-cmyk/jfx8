#![allow(clippy::field_reassign_with_default)]
#![allow(dead_code)]
//! Phase 2b route tests: exchange / refresh / accounts.
//!
//! Everything runs against `MockUpstream` + `MockCtraderBroker` — no test
//! can reach cTrader or any real broker (this code places real trades).

mod common;
use common::*;

use axum::http::{Method, StatusCode};
use jfx_api::mock::MockConfig;
use jfx_api::mock_broker::MockBrokerConfig;
use serde_json::{json, Value};
use tower::ServiceExt;

// ---------------------------------------------------------------- exchange

#[tokio::test]
async fn exchange_method_and_param_gates() {
    let (app, _, _) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(Method::OPTIONS, "/api/ctrader/exchange", &[], None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/exchange?code=x&redirect_uri=https://www.jfxjournal.site/api/ctrader/callback",
            &[("authorization", "Bearer good")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    let resp = app
        .clone()
        .oneshot(request(
            Method::GET,
            "/api/ctrader/exchange",
            &[("authorization", "Bearer good")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(resp).await["error"],
        "Missing code or redirect_uri"
    );

    let resp = app
        .clone()
        .oneshot(request(
            Method::GET,
            "/api/ctrader/exchange?code=x&redirect_uri=https://evil.example/api/ctrader/callback",
            &[("authorization", "Bearer good")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(resp).await["error"], "Invalid redirect_uri");
}

#[tokio::test]
async fn exchange_happy_path_persists_and_sets_cookie() {
    let (app, upstream, _) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/ctrader/exchange?code=abc&redirect_uri=https%3A%2F%2Fwww.jfxjournal.site%2Fapi%2Fctrader%2Fcallback",
            &[("authorization", "Bearer good-token")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        cookie.contains("jfx_ctrader_refresh=exchanged-refresh"),
        "{cookie}"
    );
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert_eq!(body_json(resp).await, json!({ "ok": true }));
    let persisted = upstream.persisted_tokens.lock().unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].new_refresh_token, "exchanged-refresh");
    assert_eq!(
        persisted[0].new_access_token.as_deref(),
        Some("exchanged-access")
    );
}

#[tokio::test]
async fn exchange_requires_auth_and_db_config() {
    let mut mock = MockConfig::default();
    mock.auth_user = None;
    let (app, _, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::GET,
            "/api/ctrader/exchange?code=abc&redirect_uri=https://www.jfxjournal.site/api/ctrader/callback",
            &[],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let mut config = test_config();
    config.supabase_service_role_key = String::new();
    let (app, _, _) = make_app_config(config, MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/ctrader/exchange?code=abc&redirect_uri=https://www.jfxjournal.site/api/ctrader/callback",
            &[("authorization", "Bearer good-token")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = body_json(resp).await;
    assert_eq!(body["code"], "ctrader_db_not_configured");
}

// ---------------------------------------------------------------- refresh

fn expired_row() -> Value {
    json!({
        "access_token": "stale",
        "access_token_expires_at": "2020-01-01T00:00:00Z",
        "refresh_token": "refresh-1",
        "default_account_id": 42,
        "is_demo": true,
    })
}

#[tokio::test]
async fn refresh_serves_cached_token_while_valid() {
    let (app, upstream, _) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/refresh",
            &[("authorization", "Bearer good-token")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["access_token"], "tok");
    assert!(body["expires_in"].as_i64().unwrap_or(0) > 60_000);
    assert!(upstream.persisted_tokens.lock().unwrap().is_empty());
}

#[tokio::test]
async fn refresh_mints_under_lease_and_persists() {
    let mut mock = MockConfig::default();
    mock.ctrader_token_row = Some(expired_row());
    let (app, upstream, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/refresh",
            &[
                ("authorization", "Bearer good-token"),
                ("cookie", "jfx_ctrader_refresh=refresh-1"),
            ],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(cookie.contains("refreshed-refresh"), "{cookie}");
    assert_eq!(body_json(resp).await, json!({ "ok": true }));
    let persisted = upstream.persisted_tokens.lock().unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].new_refresh_token, "refreshed-refresh");
    let leases = upstream.lease_calls.lock().unwrap();
    assert_eq!(
        *leases,
        vec![("user-1".to_string(), true), ("user-1".to_string(), false),]
    );
}

#[tokio::test]
async fn refresh_lease_denied_is_503_with_retry_after() {
    let mut mock = MockConfig::default();
    mock.ctrader_token_row = Some(expired_row());
    mock.lease_granted = false;
    let (app, _, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/refresh",
            &[
                ("authorization", "Bearer good-token"),
                ("cookie", "jfx_ctrader_refresh=refresh-1"),
            ],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    assert_eq!(
        body_json(resp).await["error"],
        "ctrader_refresh_in_progress"
    );
}

#[tokio::test]
async fn refresh_without_session_is_401() {
    let mut mock = MockConfig::default();
    mock.ctrader_token_row = Some(json!({
        "access_token": "stale",
        "access_token_expires_at": "2020-01-01T00:00:00Z",
        "refresh_token": "",
    }));
    let (app, _, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/refresh",
            &[("authorization", "Bearer good-token")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(resp).await["error"], "Missing cTrader session");
}

// ---------------------------------------------------------------- accounts

#[tokio::test]
async fn accounts_requires_token_and_lists_mapped() {
    let (app, _, _) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(Method::GET, "/api/ctrader/accounts", &[], None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/ctrader/accounts",
            &[("authorization", "Bearer somedirecttoken")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let accounts = body["accounts"].as_array().expect("accounts array");
    assert_eq!(accounts.len(), 2, "demo + live merged, deduped");
    assert_eq!(accounts[0]["login"], "12345");
    assert_eq!(accounts[0]["isDemo"], true);
    assert_eq!(accounts[1]["isDemo"], false);
}

#[tokio::test]
async fn accounts_creds_missing_is_503() {
    let mut config = test_config();
    config.ctrader_client_secret = String::new();
    let (app, _, _) = make_app_config(config, MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/ctrader/accounts",
            &[("authorization", "Bearer x")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body_json(resp).await["missing"],
        json!(["CTRADER_CLIENT_SECRET"])
    );
}

// ---------------------------------------------------------------- callback

#[tokio::test]
async fn callback_redirects_to_spa_or_native_deep_link() {
    let (app, _, _) = make_app(MockConfig::default(), MockBrokerConfig::default());

    async fn location(app: axum::Router, uri: &str) -> (StatusCode, String) {
        let resp = app
            .oneshot(request(Method::GET, uri, &[], None))
            .await
            .unwrap();
        let location = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        (resp.status(), location)
    }

    // Web: code (+ state when present) forwarded to the SPA root, no auth.
    assert_eq!(
        location(app.clone(), "/api/ctrader/callback?code=abc&state=xyz").await,
        (StatusCode::FOUND, "/?code=abc&state=xyz".to_string())
    );
    assert_eq!(
        location(app.clone(), "/api/ctrader/callback?code=abc").await,
        (StatusCode::FOUND, "/?code=abc".to_string())
    );
    assert_eq!(
        location(app.clone(), "/api/ctrader/callback").await,
        (StatusCode::FOUND, "/".to_string())
    );

    // Native: `jfx-native*` state deep-links into the Capacitor shell.
    assert_eq!(
        location(
            app.clone(),
            "/api/ctrader/callback?code=abc&state=jfx-native-123"
        )
        .await,
        (
            StatusCode::FOUND,
            "site.jfxjournal.app://ctrader?code=abc&state=jfx-native-123".to_string()
        )
    );

    // Values are percent-decoded then re-encoded (encodeURIComponent parity).
    assert_eq!(
        location(app, "/api/ctrader/callback?code=a%2Fb%20c").await,
        (StatusCode::FOUND, "/?code=a%2Fb%20c".to_string())
    );
}
