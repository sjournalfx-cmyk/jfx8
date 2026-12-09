//! Tests for `ctrader` pure helpers.

#[cfg(test)]
use super::*;

#[test]
fn parse_is_demo_strings() {
    assert!(!parse_is_demo(Some(&json!("false".to_string())), true));
    assert!(!parse_is_demo(Some(&json!("FALSE")), true));
    assert!(!parse_is_demo(Some(&json!("live")), true));
    assert!(parse_is_demo(Some(&json!("demo")), false));
    assert!(!parse_is_demo(Some(&json!(0)), true));
    assert!(parse_is_demo(Some(&json!(true)), false));
    assert!(parse_is_demo(Some(&json!("bogus")), true));
    assert!(!parse_is_demo(None, false));
    assert!(parse_is_demo(Some(&Value::Null), true));
}

#[test]
fn volume_conversion() {
    assert_eq!(to_volume_cents(0.01), Ok(100_000));
    assert_eq!(to_volume_cents(1.5), Ok(15_000_000));
    assert_eq!(to_volume_cents(10_000.0), Ok(1_000_000));
    assert!(to_volume_cents(0.0).is_err());
    assert!(to_volume_cents(-1.0).is_err());
    assert!(to_volume_cents(f64::NAN).is_err());
    assert!(to_volume_cents(f64::INFINITY).is_err());
}

#[test]
fn raw_key_extraction_priority() {
    let headers = vec![
        ("authorization".to_string(), "Bearer auth-key".to_string()),
        (
            "x-api-key".to_string(),
            "jfx_pat_abcdefgh_12345678901234567890123456789012".to_string(),
        ),
    ];
    assert_eq!(
        extract_raw_api_key(&headers),
        "jfx_pat_abcdefgh_12345678901234567890123456789012"
    );
    let headers = vec![("authorization".to_string(), "Token abc".to_string())];
    assert_eq!(extract_raw_api_key(&headers), "abc");
}

#[test]
fn account_choice_and_alt() {
    let accounts = vec![
        json!({ "ctidTraderAccountId": 1, "isLive": true }),
        json!({ "ctidTraderAccountId": 2, "isLive": false }),
    ];
    assert_eq!(choose_ctrader_account(&accounts, true, None).0, 2);
    assert_eq!(choose_ctrader_account(&accounts, false, None).0, 1);
    let (id, _, mismatch) = choose_ctrader_account(&accounts, true, Some(1.0));
    assert_eq!(id, 1);
    assert!(mismatch);
    let alt = find_alt_account_for_host(&accounts, true, Some(1.0)).unwrap();
    assert_eq!(js_number(alt.get("ctidTraderAccountId")), 2.0);
}
