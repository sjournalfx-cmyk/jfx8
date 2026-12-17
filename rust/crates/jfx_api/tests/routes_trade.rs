#![allow(clippy::field_reassign_with_default)]
#![allow(dead_code)]
//! Phase 2b trade-route tests (split from `routes_ctrader`).

mod common;
use common::*;

use axum::http::{Method, StatusCode};
use jfx_api::apikeys::{hash_order_params, OrderParams};
use jfx_api::mock::MockConfig;
use jfx_api::mock_broker::MockBrokerConfig;
use serde_json::json;
use tower::ServiceExt;

#[tokio::test]
async fn trade_options_and_missing_auth() {
    let (app, _, _) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(Method::OPTIONS, "/api/ctrader/trade", &[], None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let mut mock = MockConfig::default();
    mock.auth_user = None;
    let (app, _, _) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[],
            Some(json!({ "action": "check_auth" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(resp).await["error"], "missing_api_key");
}

#[tokio::test]
async fn trade_browser_check_auth_accounts_and_positions() {
    let (app, _, broker) = make_app(MockConfig::default(), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("authorization", "Bearer good-token")],
            Some(json!({ "action": "check_auth" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["accountId"], 42);
    assert_eq!(body["userId"], "user-1");

    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("authorization", "Bearer good-token")],
            Some(json!({ "action": "get_accounts" })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["defaultAccountId"], 42);
    assert_eq!(body["accounts"][0]["accountId"], 42);

    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/ctrader/trade",
            &[("authorization", "Bearer good-token")],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["positions"], json!([]));
    assert_eq!(body["orders"], json!([]));
    assert!(!broker.sent_of(2124).is_empty(), "reconcile was sent");
}

#[tokio::test]
async fn trade_pat_open_sell_payload_and_scope_gates() {
    let (app, _, broker) = make_app(pat_row(&["trades:write"]), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-sell")],
            Some(json!({ "action": "open", "symbolId": 1, "side": "sell", "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["message"], "Order submitted");
    let orders = broker.sent_of(2106);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0]["tradeSide"], 2, "sell → tradeSide 2");
    assert_eq!(orders[0]["volume"], 100_000, "0.01 lots → 100000 cents");
    assert_eq!(orders[0]["symbolId"], 1);
    assert_eq!(orders[0]["ctidTraderAccountId"], 42);

    // Read-only key cannot open.
    let (app, _, broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-read")],
            Some(json!({ "action": "open", "symbolId": 1, "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body = body_json(resp).await;
    assert_eq!(body["error"], "insufficient_scope");
    assert_eq!(body["need"], "trades:write");
    assert!(broker.sent_of(2106).is_empty());
}

#[tokio::test]
async fn trade_open_requires_idempotency_key_for_pat() {
    let (app, _, broker) = make_app(pat_row(&["trades:write"]), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT)],
            Some(json!({ "action": "open", "symbolId": 1, "volumeLots": 0.02 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(resp).await["error"], "idempotency_key_required");
    assert!(broker.sent_of(2106).is_empty(), "no order may be placed");
}

#[tokio::test]
async fn trade_open_duplicate_replays_and_conflict_409() {
    let expected_hash = hash_order_params(&OrderParams {
        account_id: 42,
        symbol_id: 1,
        side: "buy".to_string(),
        order_type: 1,
        volume_cents: 100_000,
        limit_price: None,
        stop_price: None,
        stop_loss: None,
        take_profit: None,
    });
    let mut mock = pat_row(&["trades:write"]);
    mock.idempotency_row = Some(json!({
        "user_id": "user-1",
        "params_hash": expected_hash,
        "status": "completed",
        "result": { "ok": true, "message": "Order submitted", "result": { "orderId": 9 } },
    }));
    let (app, _, broker) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-dup")],
            Some(json!({ "action": "open", "symbolId": 1, "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["deduplicated"], true);
    assert_eq!(body["result"]["orderId"], 9);
    assert!(
        broker.sent_of(2106).is_empty(),
        "duplicate must not re-open"
    );

    // Same key, different params → 409.
    let mut mock = pat_row(&["trades:write"]);
    mock.idempotency_row = Some(json!({
        "user_id": "user-1",
        "params_hash": "different-hash",
        "status": "completed",
        "result": {},
    }));
    let (app, _, broker) = make_app(mock, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-dup")],
            Some(json!({ "action": "open", "symbolId": 1 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(resp).await["error"], "idempotency_conflict");
    assert!(broker.sent_of(2106).is_empty());
}

#[tokio::test]
async fn trade_volume_and_side_validation() {
    // Negative volume → TS throws in toVolumeCents → 500 Invalid volume.
    let (app, _, broker) = make_app(pat_row(&["trades:write"]), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-vol")],
            Some(json!({ "action": "open", "symbolId": 1, "volume": -1 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body_json(resp).await["error"], "Invalid volume");
    assert!(broker.sent_of(2106).is_empty());

    // Any non-"sell" side becomes buy (preserved TS quirk).
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-side")],
            Some(json!({ "action": "buy", "symbolId": 1, "side": "hold", "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let orders = broker.sent_of(2106);
    assert_eq!(orders.last().unwrap()["tradeSide"], 1);

    // Symbol resolution by name (exact match wins over EURUSDm).
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-sym")],
            Some(json!({ "action": "open", "symbol": "EURUSD", "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let orders = broker.sent_of(2106);
    assert_eq!(orders.last().unwrap()["symbolId"], 1);
}

#[tokio::test]
async fn trade_locks_block_at_daily_limit_and_unknown_count() {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut mock = pat_row(&["trades:write"]);
    mock.locks_by_portfolio.insert(
        "pf-1".to_string(),
        Some(
            json!({ "maxTrades": { "enabled": true, "maxPerDay": 1, "unlockRequestedAt": null } }),
        ),
    );
    let mut broker_cfg = MockBrokerConfig::default();
    broker_cfg.deals = vec![json!({ "tradeData": { "openTimestamp": now_ms } })];
    let (app, upstream, broker) = make_app(mock, broker_cfg);
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-lock")],
            Some(json!({ "action": "open", "symbolId": 1, "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body = body_json(resp).await;
    assert_eq!(body["error"], "locked_by_rule");
    assert_eq!(body["rule"], "maxTrades");
    assert_eq!(body["context"]["fillsToday"], 1);
    assert_eq!(body["context"]["maxPerDay"], 1);
    assert!(
        broker.sent_of(2106).is_empty(),
        "locked order must not be placed"
    );
    assert_eq!(upstream.lock_blocks.lock().unwrap().len(), 1);

    // Unknown count (deal fetch fails) → blocked with count_unavailable.
    let mut mock = pat_row(&["trades:write"]);
    mock.locks_by_portfolio.insert(
        "pf-1".to_string(),
        Some(
            json!({ "maxTrades": { "enabled": true, "maxPerDay": 1, "unlockRequestedAt": null } }),
        ),
    );
    let mut broker_cfg = MockBrokerConfig::default();
    broker_cfg.send_errors = vec![(2133, "boom".to_string())];
    let (app, _, broker) = make_app(mock, broker_cfg);
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/ctrader/trade",
            &[("x-api-key", PAT), ("idempotency-key", "k-lock2")],
            Some(json!({ "action": "open", "symbolId": 1, "volume": 0.01 })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body = body_json(resp).await;
    assert_eq!(body["context"]["reason"], "count_unavailable");
    assert!(broker.sent_of(2106).is_empty());
}
