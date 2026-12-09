//! Route tests (health/auth/CORS/diagnostics/proxies): shapes probed
//! from the Python app via FastAPI TestClient with mocks.

mod common;
use common::*;

use axum::http::{HeaderValue, StatusCode};
use serde_json::json;
use vps_manager::bridge::BridgeError;
use vps_manager::runner::validate_argv;

#[tokio::test]
async fn health_public_and_degraded() {
    let fx = fixture();
    let (status, headers, text) = call(&fx.app, request("GET", "/health", None, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"status":"ok","bridge":{"bridge_ok":true}})
    );
    assert_eq!(
        header_str(&headers, "content-type"),
        Some("application/json".to_string())
    );
    // Starlette adds Vary: Origin even without an Origin header.
    assert_eq!(header_str(&headers, "vary"), Some("Origin".to_string()));

    fx.bridge.set_reply(
        "/health",
        Err(BridgeError::Unreachable("refused".to_string())),
    );
    let (status, _, text) = call(&fx.app, request("GET", "/health", None, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"status":"degraded","bridge":"unreachable"})
    );
}

#[tokio::test]
async fn auth_required_and_precedes_validation() {
    let fx = fixture();
    for key in [None, Some(""), Some("wrong")] {
        let (status, _, text) = call(
            &fx.app,
            request("GET", "/api/broker/diagnostics", key, None),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json_body(&text), json!({"detail":"Invalid API key"}));
    }
    // Bad key beats bad body (FastAPI dependency ordering).
    let (status, _, _) = call(
        &fx.app,
        request("POST", "/api/mt5/order", Some("wrong"), Some(json!({}))),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Health stays public.
    let (status, _, _) = call(&fx.app, request("GET", "/health", None, None)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn cors_simple_and_preflight() {
    let fx = fixture();
    let mut req = request("GET", "/health", None, None);
    req.headers_mut()
        .insert("origin", HeaderValue::from_static("https://example.com"));
    let (status, headers, _) = call(&fx.app, req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header_str(&headers, "access-control-allow-origin"),
        Some("https://example.com".to_string())
    );
    assert_eq!(
        header_str(&headers, "access-control-allow-credentials"),
        Some("true".to_string())
    );
    assert_eq!(header_str(&headers, "vary"), Some("Origin".to_string()));

    let mut req = request("OPTIONS", "/api/mt5/account", None, None);
    req.headers_mut()
        .insert("origin", HeaderValue::from_static("https://example.com"));
    req.headers_mut().insert(
        "access-control-request-method",
        HeaderValue::from_static("GET"),
    );
    req.headers_mut().insert(
        "access-control-request-headers",
        HeaderValue::from_static("X-API-Key"),
    );
    let (status, headers, text) = call(&fx.app, req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(text, "OK");
    assert_eq!(
        header_str(&headers, "access-control-allow-methods"),
        Some("DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT, QUERY".to_string())
    );
    assert_eq!(
        header_str(&headers, "access-control-max-age"),
        Some("600".to_string())
    );
    assert_eq!(
        header_str(&headers, "access-control-allow-headers"),
        Some("X-API-Key".to_string())
    );
    assert_eq!(
        header_str(&headers, "access-control-allow-origin"),
        Some("https://example.com".to_string())
    );

    // Non-preflight OPTIONS falls through to 405.
    let mut req = request("OPTIONS", "/health", None, None);
    req.headers_mut()
        .insert("origin", HeaderValue::from_static("https://example.com"));
    let (status, _, _) = call(&fx.app, req).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn diagnostics_shape_and_runner_calls() {
    let fx = fixture();
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/broker/diagnostics", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body = json_body(&text);
    assert_eq!(body["system"]["uptime"], "up 3 days");
    assert_eq!(
        body["system"]["memory"],
        json!({"total_mb":"8062","used_mb":"1234","free_mb":"5000"})
    );
    assert_eq!(
        body["services"]["mt5_terminal"],
        json!({"running":true,"pid":4242})
    );
    assert_eq!(
        body["services"]["mt5_bridge"],
        json!({"reachable":true,"status_code":200})
    );
    assert_eq!(body["users"], json!({"active":0,"connected":0}));
    // Every recorded argv passed the whitelist (no process really ran:
    // the mock validates before "executing", and these all validate).
    for argv in fx.runner.calls.lock().expect("calls").iter() {
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        assert!(
            validate_argv(&refs).is_ok(),
            "non-whitelisted argv attempted: {argv:?}"
        );
    }
}

#[tokio::test]
async fn proxies_and_validation() {
    let fx = fixture();
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/mt5/positions", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        text,
        "{\"positions\":[{\"ticket\":7,\"symbol\":\"EURUSD\"}]}"
    );

    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/mt5/history/EURUSD", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&text), json!({"proxied":"/history/EURUSD"}));

    let (status, _, text) = call(
        &fx.app,
        request(
            "GET",
            "/api/mt5/rates/EURUSD?timeframe=H1&count=5",
            Some(KEY),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"proxied":"/rates/EURUSD?timeframe=H1&count=5"})
    );

    // Hostile symbol: rejected, never proxied (recorded calls prove it).
    let before = fx.bridge.proxy_calls.lock().expect("calls").len();
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/mt5/history/..%2Forder", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(&text)["detail"][0]["type"],
        "string_pattern_mismatch"
    );
    assert_eq!(fx.bridge.proxy_calls.lock().expect("calls").len(), before);

    // Bad count -> pydantic-style int_parsing.
    let (status, _, text) = call(
        &fx.app,
        request("GET", "/api/mt5/rates/EURUSD?count=abc", Some(KEY), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(&text),
        json!({"detail":[{"type":"int_parsing","loc":["query","count"],"msg":"Input should be a valid integer, unable to parse string as an integer","input":"abc"}]})
    );

    // Order defaults + explicit null sl (tri-state).
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/mt5/order",
            Some(KEY),
            Some(json!({"symbol":"EURUSD","sl":null,"tp":2})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"proxied":"/order","body":{"symbol":"EURUSD","volume":0.01,"direction":"BUY","sl":null,"tp":2.0}})
    );

    // Missing symbol -> 422 mirroring pydantic.
    let (status, _, text) = call(
        &fx.app,
        request("POST", "/api/mt5/order", Some(KEY), Some(json!({}))),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json_body(&text),
        json!({"detail":[{"type":"missing","loc":["body","symbol"],"msg":"Field required","input":{}}]})
    );

    // Close: string ticket coerces; fractional rejects.
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/mt5/close",
            Some(KEY),
            Some(json!({"ticket":"42"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&text),
        json!({"proxied":"/close","body":{"ticket":42}})
    );
    let (status, _, text) = call(
        &fx.app,
        request(
            "POST",
            "/api/mt5/close",
            Some(KEY),
            Some(json!({"ticket":42.5})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_body(&text)["detail"][0]["type"], "int_from_float");
}
