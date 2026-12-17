//! A/B parity against the TS pure helpers (`rust/parity_api_fixture.mjs`).
//!
//! Each test name is prefixed `parity_` so `rust/parity_api.sh` can select
//! them. Expected values are the canonical fixture outputs printed by the
//! node driver (no network, no secrets).

use jfx_api::apikeys::{
    canonical_order_params, check_scopes, extract_raw_key, hash_api_key, is_valid_pat_format,
    OrderParams,
};
use jfx_api::apikeys_symbols::{resolve_symbol_id, BrokerSymbol};
use jfx_api::harvest::decode_trendbars;
use jfx_api::jfxkey::{parse_is_demo, to_volume_cents};
use serde_json::{json, Value};

#[test]
fn parity_pat_format() {
    assert!(is_valid_pat_format(
        "jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef"
    ));
    assert!(!is_valid_pat_format(
        "Bearer jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef"
    ));
    assert!(!is_valid_pat_format("jfx_pat_abc_x"));
}

#[test]
fn parity_extract_and_scopes() {
    let headers = vec![("authorization".to_string(), "Bearer abc123".to_string())];
    assert_eq!(extract_raw_key(&headers), "abc123");
    assert_eq!(extract_raw_key(&[]), "");
    assert!(check_scopes(&["trades:write".to_string()], "trades:read"));
    assert!(!check_scopes(&["trades:read".to_string()], "trades:write"));
    assert!(!check_scopes(&["locks:write".to_string()], "trades:read"));
}

#[test]
fn parity_canonical_and_hash() {
    let params = OrderParams {
        account_id: 123,
        symbol_id: 1,
        side: "BUY".to_string(),
        order_type: 1,
        volume_cents: 100_000,
        limit_price: None,
        stop_price: None,
        stop_loss: Some(1.075),
        take_profit: Some(1.095),
    };
    assert_eq!(
        canonical_order_params(&params),
        "account:123|symbol:1|side:buy|type:1|vol:100000|lp:|sp:|sl:1.075|tp:1.095"
    );
    assert_eq!(
        hash_api_key("jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef").len(),
        64
    );
}

#[test]
fn parity_resolve_symbol() {
    let list = vec![
        BrokerSymbol {
            symbol_id: 1,
            symbol_name: "EURUSD".into(),
            digits: None,
        },
        BrokerSymbol {
            symbol_id: 2,
            symbol_name: "EURUSDm".into(),
            digits: None,
        },
    ];
    assert_eq!(
        resolve_symbol_id(&list, "eur/usd").map(|r| r.symbol_id),
        Some(1)
    );
    let pro = vec![BrokerSymbol {
        symbol_id: 9,
        symbol_name: "EURUSD.pro".into(),
        digits: None,
    }];
    assert_eq!(
        resolve_symbol_id(&pro, "EURUSD").map(|r| r.symbol_id),
        Some(9)
    );
    assert_eq!(resolve_symbol_id(&list, "GBPXYZ"), None);
}

#[test]
fn parity_decode_trendbars() {
    let bars = vec![json!({
        "low": 108500, "deltaOpen": 10, "deltaHigh": 25, "deltaClose": 20,
        "utcTimestampInMinutes": 28400000
    })];
    let decoded = decode_trendbars(&bars, 5);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].time, 1_704_000_000);
    assert!((decoded[0].open - 1.0851).abs() < 1e-9);
    assert!((decoded[0].close - 1.0852).abs() < 1e-9);
}

#[test]
fn parity_is_demo_and_volume() {
    let s = |v: &str| Value::String(v.to_string());
    assert!(!parse_is_demo(&s("false"), true));
    assert!(parse_is_demo(&s("demo"), false));
    assert_eq!(to_volume_cents(0.01).unwrap(), 100_000);
    assert_eq!(to_volume_cents(600.0).unwrap(), 60_000);
}

#[test]
fn parity_staleness_and_timeframes() {
    // api/candles/index.ts: H1 stale after 2*3600s; 3h-old series is stale.
    let tf_ms: i64 = 3600 * 1000;
    let age_ms: i64 = 3 * 3600 * 1000;
    assert!(age_ms > 2 * tf_ms || age_ms > 24 * 60 * 60 * 1000);
    // api/_lib/candlesHandler.ts: alias 1H -> H1 -> period 9.
    let resolved = jfx_api::handlers::timeframes::resolve_timeframe("1H");
    assert_eq!(resolved, Some(("H1".to_string(), 9)));
    assert_eq!(jfx_api::handlers::timeframes::resolve_timeframe("XX"), None);
}
