#![allow(clippy::field_reassign_with_default)]
#![allow(dead_code)]
//! Route tests for `POST|GET /api/charts/render` (mock upstream, no network).

mod common;

use axum::http::{Method, StatusCode};
use common::{body_json, make_app, pat_row, request, PAT};
use jfx_api::harvest::Bar;
use jfx_api::mock::MockConfig;
use jfx_api::mock_broker::MockBrokerConfig;
use serde_json::{json, Value};
use tower::ServiceExt;

fn fixture_bars_json() -> Vec<Value> {
    let anchors: [(usize, f64); 9] = [
        (0, 1.2700),
        (20, 1.2840),
        (38, 1.2620),
        (55, 1.2760),
        (73, 1.2560),
        (90, 1.2690),
        (105, 1.2500),
        (120, 1.2600),
        (149, 1.2380),
    ];
    let mut out = Vec::new();
    for i in 0..150usize {
        let mut price = anchors[anchors.len() - 1].1;
        for w in anchors.windows(2) {
            let (i0, p0) = w[0];
            let (i1, p1) = w[1];
            if i >= i0 && i <= i1 {
                price = p0 + (p1 - p0) * (i - i0) as f64 / (i1 - i0) as f64;
                break;
            }
        }
        let close = price + ((i as f64) * 0.9).sin() * 0.00018;
        out.push(json!({
            "time": 1_700_000_000 + (i as i64) * 3600,
            "open": price,
            "high": price.max(close) + 0.0004,
            "low": price.min(close) - 0.0004,
            "close": close,
        }));
    }
    out
}

fn inline_body(format: &str) -> Value {
    json!({
        "symbol": "GBPUSD",
        "timeframe": "H1",
        "count": 150,
        "bars": fixture_bars_json(),
        "auto": true,
        "format": format,
        "annotations": [
            {"type": "hline", "price": 1.25, "label": "Demand", "style": "dashed"},
            {"type": "trade", "side": "sell", "entry": 1.26, "stopLoss": 1.266, "takeProfit": 1.248}
        ]
    })
}

#[tokio::test]
async fn charts_requires_api_key() {
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    // No key at all.
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[],
            Some(inline_body("png")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = body_json(resp).await;
    assert_eq!(body["error"], "missing_api_key");
    // Malformed key.
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", "jfx_pat_short")],
            Some(inline_body("png")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn charts_bad_spec_is_400_with_code() {
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let bad_bodies = vec![
        // unknown timeframe
        json!({"symbol": "GBPUSD", "timeframe": "X9", "bars": fixture_bars_json()}),
        // unknown annotation type
        json!({"symbol": "GBPUSD", "bars": fixture_bars_json(),
               "annotations": [{"type": "scribble", "price": 1.0}]}),
        // trade with stop-loss == entry
        json!({"symbol": "GBPUSD", "bars": fixture_bars_json(),
               "annotations": [{"type": "trade", "side": "buy", "entry": 1.0, "stopLoss": 1.0, "takeProfit": 1.1}]}),
        // empty bars
        json!({"symbol": "GBPUSD", "bars": []}),
        // missing symbol
        json!({"bars": fixture_bars_json()}),
    ];
    for bad in bad_bodies {
        let resp = app
            .clone()
            .oneshot(request(
                Method::POST,
                "/api/charts/render",
                &[("X-API-Key", PAT)],
                Some(bad.clone()),
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "body {bad} must be 400"
        );
        let body = body_json(resp).await;
        assert!(body["error"].is_string(), "error code present: {body}");
        assert!(body["message"].is_string(), "message present: {body}");
    }
    // Too many bars.
    let many = json!({
        "symbol": "GBPUSD",
        "bars": (0..1001).map(|i| json!({
            "time": 1700000000i64 + i * 3600, "open": 1.0, "high": 1.1, "low": 0.9, "close": 1.05
        })).collect::<Vec<_>>(),
    });
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(many),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_json(resp).await;
    assert_eq!(body["error"], "too_many_bars");
}

#[tokio::test]
async fn charts_png_with_inline_bars() {
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("Authorization", &format!("Bearer {PAT}"))],
            Some(inline_body("png")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body");
    assert_eq!(&bytes[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    assert!(bytes.len() > 2000, "png too small: {}", bytes.len());
}

#[tokio::test]
async fn charts_json_format_returns_detected() {
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(inline_body("json")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["symbol"], "GBPUSD");
    assert_eq!(body["timeframe"], "H1");
    assert_eq!(body["bars_used"], 150);
    assert_eq!(body["detected"]["bos"]["direction"], "down");
    assert!(body["detected"]["swings"].as_array().is_some_and(|a| !a.is_empty()));
    assert_eq!(body["detected"]["trend"]["direction"], "down");
    let b64 = body["image_base64"].as_str().expect("base64 png");
    assert!(b64.starts_with("iVBORw0KGgo"), "PNG base64 prefix: {b64:.16}");
}

#[tokio::test]
async fn charts_loads_bars_via_candles_seam_when_absent() {
    let mut cfg = pat_row(&["trades:read"]);
    cfg.ctrader_bars = fixture_bars_json()
        .iter()
        .map(|v| serde_json::from_value::<Bar>(v.clone()).unwrap())
        .collect();
    cfg.ctrader_symbols = vec![json!({"symbolId": 9, "symbolName": "GBPUSD", "digits": 5})];
    let (app, _up, _broker) = make_app(cfg, MockBrokerConfig::default());
    let resp = app
        .clone()
        .oneshot(request(
            Method::GET,
            "/api/charts/render?symbol=GBPUSD&timeframe=H1&count=150&auto=true&format=json",
            &[("X-API-Key", PAT)],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["bars_used"], 150);
    assert!(body["detected"]["bos"]["direction"] == "down");
    // Unknown symbol against the seam -> 400 symbol_not_found.
    let resp = app
        .oneshot(request(
            Method::GET,
            "/api/charts/render?symbol=XXXUSD&timeframe=H1&count=10",
            &[("X-API-Key", PAT)],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn charts_insufficient_scope_is_403() {
    let (app, _up, _broker) = make_app(pat_row(&["calendar:read"]), MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(inline_body("png")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn charts_rate_limited_is_429() {
    let mut cfg = pat_row(&["trades:read"]);
    cfg.api_key_rpc = Ok(false);
    let (app, _up, _broker) = make_app(cfg, MockBrokerConfig::default());
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(inline_body("png")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("60")
    );
}

#[tokio::test]
async fn charts_json_with_method_returns_analysis() {
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let mut body = inline_body("json");
    body["method"] = json!("price_action");
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(body),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["method"], "price_action");
    assert_eq!(body["analysis"]["method"], "price_action");
    assert!(body["analysis"]["bias"].is_string());
    let objects = body["analysis"]["objects"]
        .as_array()
        .expect("analysis objects");
    assert!(!objects.is_empty(), "objects: {body}");
    for o in objects {
        assert!(
            o["reason"].as_str().is_some_and(|r| !r.is_empty()),
            "object reason present: {o}"
        );
        assert!(o["bar_times"].as_array().is_some_and(|a| !a.is_empty()));
    }
    // Bad method is a 400 invalid_spec; absent style defaults to target with
    // the explained SMC method, while explicit hark keeps legacy smc_lite.
    let mut bad = inline_body("json");
    bad["method"] = json!("astrology");
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(bad),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(inline_body("json")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["style"], "target");
    assert_eq!(body["method"], "smc");
    assert_eq!(body["analysis"]["method"], "smc");
    let mut hark_body = inline_body("json");
    hark_body["style"] = json!("hark");
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(hark_body),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["style"], "hark");
    assert_eq!(body["method"], "smc_lite");
    assert_eq!(body["analysis"]["method"], "smc_lite");
    assert!(body["analysis"]["trade"].is_null());
}

#[tokio::test]
async fn charts_legend_flag_parsed_and_analysis_unchanged() {
    // `"legend": true` (opt-in panel/badges) and the default (off) return
    // the same JSON analysis — only the PNG differs. A non-boolean legend
    // is a 400.
    let (app, _up, _broker) = make_app(pat_row(&["trades:read"]), MockBrokerConfig::default());
    let analysis_of = |body: &Value| {
        (
            body["analysis"]["method"].clone(),
            body["analysis"]["objects"].clone(),
            body["analysis"]["trade"].clone(),
        )
    };
    let mut with_legend = inline_body("json");
    with_legend["method"] = json!("price_action");
    with_legend["legend"] = json!(true);
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(with_legend),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "legend:true");
    let body_on = body_json(resp).await;
    assert_eq!(body_on["method"], "price_action");

    let mut bad = inline_body("json");
    bad["legend"] = json!("yes");
    let resp = app
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(bad),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_json(resp).await;
    assert_eq!(body["error"], "invalid_spec", "{body}");

    let mut off = inline_body("json");
    off["method"] = json!("price_action");
    let resp = app
        .oneshot(request(
            Method::POST,
            "/api/charts/render",
            &[("X-API-Key", PAT)],
            Some(off),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body_off = body_json(resp).await;
    assert_eq!(
        analysis_of(&body_off),
        analysis_of(&body_on),
        "legend flag must not change the JSON analysis"
    );
}

#[test]
fn mock_config_fixture_sanity() {
    // Guard against fixture drift in the seam test above.
    let cfg = MockConfig::default();
    assert!(!cfg.ctrader_symbols.is_empty());
}
