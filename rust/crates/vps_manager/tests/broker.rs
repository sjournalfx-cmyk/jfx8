//! Broker lifecycle tests (credentials/sync/status/disconnect + edges).

mod common;
use common::*;

use axum::http::StatusCode;
use serde_json::{json, Value};
use vps_manager::bridge::BridgeError;

#[tokio::test]
async fn broker_lifecycle() {
    let fx = fixture();
    // Unknown status: 3-key shape.
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/nobody", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"connected":false,"mt_terminal_status":"disconnected","broker_sync_enabled":false})
    );

    // Missing user_id query -> 422 (query validation before body handling).
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/credentials",
            Some(KEY),
            Some(json!({"server":"S","login":"1","password":"p"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(&text),
        json!({"detail":[{"type":"missing","loc":["query","user_id"],"msg":"Field required","input":null}]})
    );

    // Missing body -> Python latent plain 500 (with no CORS headers).
    let (status, headers, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/credentials?user_id=u1",
            Some(KEY),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(text, "Internal Server Error");
    assert!(
        header_str(&headers, "vary").is_none(),
        "plain 500 bypasses CORS: {headers:?}"
    );

    // Store credentials (login matches the mock bridge account 12345).
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/credentials?user_id=u1",
            Some(KEY),
            Some(json!({"server":"S","login":"12345","password":"pw","id_token":"jwt123"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"status":"ok","message":"Credentials stored"})
    );

    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/u1", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body = json_body(&text);
    assert_eq!(body["mt_terminal_status"], "credentials_stored");
    assert_eq!(body["broker_server"], "S");
    assert_eq!(body["broker_login"], "12345");
    assert_eq!(body["last_sync_at"], Value::Null);
    assert_eq!(body["bridge_reachable"], true);
    assert_eq!(body["mt5_running"], true);
    assert_eq!(body["account"], Value::Null);
    assert!(
        body.get("password").is_none()
            && body.get("id_token").is_none()
            && body.get("sync_key").is_none()
    );

    // Matched state with no sync yet: account last_sync_at is null (not now).
    let (_, _, text) = call(&fx.app, request("GET", "/api/mt5/account", Some(KEY), None)).await;
    assert_eq!(json_body(&text)["last_sync_at"], Value::Null);

    // Sync unknown user -> 404 detail.
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"nobody","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(&text),
        json!({"detail":"No credentials found for this user"})
    );

    // Sync ok -> connected; edge received payload + headers data.
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"u1","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body = json_body(&text);
    assert_eq!(body["synced"], true);
    assert_eq!(body["status"], 200);
    assert!(body["last_sync_at"]
        .as_str()
        .is_some_and(|s| s.ends_with("+00:00")));
    {
        let edge = fx.bridge.edge_calls.lock().expect("edge");
        assert_eq!(edge.len(), 1);
        let (payload, sync_key, id_token) = &edge[0];
        assert_eq!(sync_key, "k");
        assert_eq!(id_token.as_deref(), Some("jwt123"));
        assert_eq!(payload["openPositions"][0]["ticket"], 7);
        assert_eq!(payload["trades"][0]["ticket"], 1);
        assert_eq!(payload["isHeartbeat"], true);
        assert_eq!(payload["user_id"], "u1");
    }

    // Account merges the matched state's last_sync_at.
    let (_, _, text) = call(&fx.app, request("GET", "/api/mt5/account", Some(KEY), None)).await;
    let body = json_body(&text);
    assert_eq!(body["broker_login"], 12345);
    assert_eq!(body["account_name"], "Tester");
    assert_eq!(body["account_type"], "BrokerCo");
    assert_eq!(body["account_status"], "Active");
    assert!(body["last_sync_at"]
        .as_str()
        .is_some_and(|s| s.ends_with("+00:00")));
    assert_eq!(body["broker_sync_enabled"], true);
    assert_eq!(body["mt_terminal_status"], "connected");

    // Diagnostics now counts u1 as active+connected.
    let (_, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/diagnostics", Some(KEY), None),
    )
    .await;
    assert_eq!(json_body(&text)["users"], json!({"active":1,"connected":1}));

    // Disconnect (and unknown-user disconnect is still ok).
    for uri in ["/api/broker/disconnect/u1", "/api/broker/disconnect/nobody"] {
        let (status, _, text) = call(&fx.app, request("POST", uri, Some(KEY), None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json_body(&text),
            json!({"status":"ok","message":"Disconnected"})
        );
    }
    let (_, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/u1", Some(KEY), None),
    )
    .await;
    let body = json_body(&text);
    assert_eq!(body["connected"], false);
    assert_eq!(body["mt_terminal_status"], "disconnected");
    assert!(
        body["last_sync_at"].as_str().is_some(),
        "last_sync_at preserved across disconnect"
    );
}

#[tokio::test]
async fn sync_failure_branches() {
    let fx = fixture();
    // Seed credentials through the real route.
    let (status, _, _) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/credentials?user_id=u1",
            Some(KEY),
            Some(json!({"server":"S","login":"12345","password":"pw"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Edge rejects: status forwarded, last_error set, state status kept.
    fx.bridge.set_edge(403, None);
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"u1","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(&text),
        json!({"detail":"Sync rejected by edge function: 403"})
    );
    let (_, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/u1", Some(KEY), None),
    )
    .await;
    let body = json_body(&text);
    assert_eq!(body["mt_terminal_status"], "credentials_stored");
    assert_eq!(body["last_error"], "Sync rejected by edge function: 403");

    // Edge transport failure: auth_failed + 503 asymmetric strings.
    fx.bridge
        .set_edge(200, Some("connection refused".to_string()));
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"u1","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        json_body(&text),
        json!({"detail":"MT5 bridge unreachable: connection refused"})
    );
    let (_, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/u1", Some(KEY), None),
    )
    .await;
    let body = json_body(&text);
    assert_eq!(body["mt_terminal_status"], "auth_failed");
    assert_eq!(body["last_error"], "Bridge unreachable: connection refused");

    // Bridge down during sync: 503 propagated, state untouched.
    fx.bridge.set_edge(200, None);
    fx.bridge.set_reply(
        "/account",
        Err(BridgeError::Unreachable("down".to_string())),
    );
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"u1","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        json_body(&text),
        json!({"detail":"MT5 bridge unreachable: down"})
    );
    let (_, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/status/u1", Some(KEY), None),
    )
    .await;
    assert_eq!(
        json_body(&text)["mt_terminal_status"],
        "auth_failed",
        "unchanged from before"
    );

    // Non-dict positions: generic sync failure.
    fx.bridge.set_reply(
        "/account",
        Ok(json!({"login":12345,"server":"Broker-Demo"})),
    );
    fx.bridge.set_reply("/positions", Ok(json!([1, 2, 3])));
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/broker/sync",
            Some(KEY),
            Some(json!({"user_id":"u1","sync_key":"k"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        json_body(&text),
        json!({"detail":"Sync failed: 'list' object has no attribute 'get'"})
    );
}

#[tokio::test]
async fn routing_edges_and_legacy_sync() {
    let fx = fixture();
    let (status, _, text) = call(&fx.app, request("GET", "/nope", Some(KEY), None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json_body(&text), json!({"detail":"Not Found"}));

    let (status, headers, text) = call(&fx.app, request("POST", "/health", Some(KEY), None)).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(json_body(&text), json!({"detail":"Method Not Allowed"}));
    assert_eq!(header_str(&headers, "allow"), Some("GET".to_string()));

    let (status, headers, _) = call(&fx.app, request("GET", "/health/", None, None)).await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        header_str(&headers, "location"),
        Some("/health".to_string())
    );

    // With a Host header the redirect location is absolute (Starlette-style).
    let mut req = request("GET", "/health/", None, None);
    req.headers_mut().insert(
        "host",
        axum::http::HeaderValue::from_static("example.test:8443"),
    );
    let (status, headers, _) = call(&fx.app, req).await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        header_str(&headers, "location"),
        Some("http://example.test:8443/health".to_string())
    );

    // Legacy sync always refuses (after proxying).
    let (status, _, text) = call(&fx.app, request("POST", "/api/mt5/sync", Some(KEY), None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"synced":false,"status":401,"error":"Unauthenticated legacy sync is disabled"})
    );

    // Bridge HTTP error propagates status + raw text detail.
    fx.bridge.set_reply(
        "/positions",
        Err(BridgeError::Http {
            status: 418,
            body: "teapot bridge".to_string(),
        }),
    );
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/mt5/positions", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::IM_A_TEAPOT);
    assert_eq!(json_body(&text), json!({"detail":"teapot bridge"}));
}
