#![allow(clippy::field_reassign_with_default)]
#![allow(dead_code)]
//! Phase 2b trade tests: close/modify/cancel/proxy/summary/raw-token.

mod common;
use common::*;

use axum::http::{Method, StatusCode};
use jfx_api::mock::MockConfig;
use jfx_api::mock_broker::MockBrokerConfig;
use serde_json::{json, Value};
use tower::ServiceExt;

#[tokio::test]
async fn trade_close_modify_cancel_and_unknown() {
    let (app, _, broker) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let auth = ("authorization", "Bearer good-token");

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[auth],
            Some(json!({ "action": "close" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(resp).await["error"], "Missing positionId");

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[auth],
            Some(json!({ "action": "close", "positionId": 7, "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["message"], "Position closed");
    let closes = broker.sent_of(2111);
    assert_eq!(closes[0]["positionId"], 7);
    assert_eq!(closes[0]["volume"], 100_000);

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[auth],
            Some(json!({ "action": "modify_position", "positionId": 7, "stopLoss": 1.08, "takeProfit": 1.12 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mods = broker.sent_of(2110);
    assert_eq!(mods[0]["guaranteedStopLoss"], false);
    assert_eq!(mods[0]["stopLoss"], 1.08);

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[auth],
            Some(json!({ "action": "cancel_order", "orderId": 3 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["message"], "Pending order cancelled");

    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[auth],
            Some(json!({ "action": "frobnicate" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(resp).await["error"],
        "Unknown action 'frobnicate'"
    );
}

#[tokio::test]
async fn trade_proxy_browser_only_and_allowlist() {
    // PAT (non-browser) proxy → 403.
    let (app, _, _) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT)],
            Some(json!({ "action": "proxy", "payloadType": 2114, "payload": {} })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Browser session: unsupported payload type → 400; supported → forced account.
    let (app, _, broker) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("authorization", "Bearer good-token")],
            Some(json!({ "action": "proxy", "payloadType": 9999, "payload": {} })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(resp).await["error"],
        "unsupported_browser_operation"
    );

    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("authorization", "Bearer good-token")],
            Some(json!({
                "action": "proxy",
                "payloadType": 2114,
                "payload": { "ctidTraderAccountId": 999, "clientSecret": "evil" },
            })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sent = broker.sent_of(2114);
    let last = sent.last().expect("symbols sent");
    assert_eq!(
        last["ctidTraderAccountId"], 42,
        "account forced server-side"
    );
    assert!(last.get("clientSecret").is_none(), "credentials stripped");
}

#[tokio::test]
async fn trade_account_summary_scope_gate() {
    let (app, _, _) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT)],
            Some(json!({ "action": "account_summary" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(body_json(resp).await["need"], "account:read");

    let (app, _, _) = make_app(pat_row(&["account:read"]), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT)],
            Some(json!({ "action": "account_summary" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["balance"], 1000.0);
    assert_eq!(body["equity"], 1005.0);
    assert_eq!(body["swapFree"], true);
}

#[tokio::test]
async fn trade_raw_token_fallback_when_session_invalid() {
    let mut mock = MockConfig::default();
    mock.auth_user = None;
    let (app, _, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("authorization", "Bearer raw-ctrader-token")],
            Some(json!({ "action": "check_auth" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["userId"], Value::Null);
}
