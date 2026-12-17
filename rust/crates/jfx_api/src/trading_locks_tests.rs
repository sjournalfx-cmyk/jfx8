//! Rust port of `api/_lib/tradingLocks.test.ts` (same cases, same messages).

use chrono::{TimeZone, Utc};

use super::*;
use serde_json::json;

fn acct(id: &Value) -> Value {
    json!([{ "provider": "ctrader", "externalAccountId": id.to_string().trim_matches('"') }])
}

fn locks_from(value: Value) -> PortfolioLocks {
    serde_json::from_value(value).expect("locks fixture parses")
}

fn input() -> LockInput<'static> {
    LockInput {
        symbol_id: f64::NAN,
        volume_lots: 0.01,
        fills_today: Some(0),
        timezone: None,
    }
}

#[test]
fn match_portfolios_empty_when_nothing_linked() {
    assert!(match_portfolios_for_account(&[], 123).is_empty());
    let rows = vec![json!({ "id": "p1", "accounts": acct(&json!(999)) })];
    assert!(match_portfolios_for_account(&rows, 123).is_empty());
    let rows = vec![json!({
        "id": "p1",
        "accounts": [{ "provider": "mt5", "externalAccountId": "123" }]
    })];
    assert!(match_portfolios_for_account(&rows, 123).is_empty());
}

#[test]
fn match_portfolios_string_number_coercion() {
    let rows = vec![json!({ "id": "p1", "name": "Main", "accounts": acct(&json!(123)) })];
    let ids: Vec<String> = match_portfolios_for_account(&rows, 123)
        .into_iter()
        .map(|b| b.id)
        .collect();
    assert_eq!(ids, ["p1"]);
    // externalAccountId as a JSON number also matches (String() coercion).
    let rows = vec![json!({
        "id": "p1",
        "accounts": [{ "provider": "ctrader", "externalAccountId": 123 }]
    })];
    assert_eq!(match_portfolios_for_account(&rows, 123).len(), 1);
}

#[test]
fn match_portfolios_ordering() {
    let rows = vec![
        json!({ "id": "arch", "accounts": acct(&json!(7)), "is_archived": true, "created_at": "2024-01-01" }),
        json!({ "id": "new", "accounts": acct(&json!(7)), "created_at": "2026-01-01" }),
        json!({ "id": "old", "accounts": acct(&json!(7)), "created_at": "2025-01-01" }),
        json!({ "id": "def", "accounts": acct(&json!(7)), "is_default": true, "created_at": "2026-06-01" }),
    ];
    let ids: Vec<String> = match_portfolios_for_account(&rows, 7)
        .into_iter()
        .map(|b| b.id)
        .collect();
    assert_eq!(ids, ["def", "old", "new", "arch"]);
}

#[test]
fn match_portfolios_keeps_archived_with_flags() {
    let rows = vec![json!({
        "id": "p1", "accounts": acct(&json!(5)), "is_archived": true, "is_default": true
    })];
    assert_eq!(
        match_portfolios_for_account(&rows, 5),
        vec![PortfolioBinding {
            id: "p1".to_string(),
            name: None,
            is_default: true,
            is_archived: true,
            created_at: None,
        }]
    );
}

#[test]
fn pending_raise_not_applied_before_elapsed() {
    let now = parse_ts_ms("2026-01-02T10:00:00Z").unwrap();
    let locks = locks_from(json!({
        "maxTrades": {
            "enabled": true, "maxPerDay": 2, "unlockRequestedAt": null,
            "pendingChange": {
                "value": { "maxPerDay": 5 },
                "requestedAt": "2026-01-02T09:59:00Z"
            }
        }
    }));
    let mut inp = input();
    inp.fills_today = Some(2);
    assert!(matches!(
        evaluate_locks(Some(&locks), &inp, now),
        LockVerdict::Blocked {
            rule: "maxTrades",
            ..
        }
    ));
}

#[test]
fn pending_raise_merges_after_elapsed() {
    let now = parse_ts_ms("2026-01-02T10:00:00Z").unwrap();
    let requested = Utc
        .timestamp_millis_opt(now - LOCK_UNLOCK_COOLDOWN_MS - 1000)
        .single()
        .unwrap()
        .to_rfc3339();
    let locks = locks_from(json!({
        "maxTrades": {
            "enabled": true, "maxPerDay": 2, "unlockRequestedAt": null,
            "pendingChange": { "value": { "maxPerDay": 5 }, "requestedAt": requested }
        }
    }));
    let normalized = normalize_locks(&locks, now);
    assert_eq!(
        normalized.max_trades.as_ref().map(|r| r.max_per_day),
        Some(5.0)
    );
    assert!(normalized
        .max_trades
        .as_ref()
        .is_some_and(|r| r.pending_change.is_none()));
    let mut inp = input();
    inp.fills_today = Some(2);
    assert_eq!(
        evaluate_locks(Some(&locks), &inp, now),
        LockVerdict::Allowed
    );
}

#[test]
fn future_pending_timestamp_ignored_not_clamped() {
    let now = parse_ts_ms("2026-01-02T10:00:00Z").unwrap();
    let requested = Utc
        .timestamp_millis_opt(now + 60_000)
        .single()
        .unwrap()
        .to_rfc3339();
    let locks = locks_from(json!({
        "maxTrades": {
            "enabled": true, "maxPerDay": 2, "unlockRequestedAt": null,
            "pendingChange": { "value": { "maxPerDay": 5 }, "requestedAt": requested }
        }
    }));
    let normalized = normalize_locks(&locks, now);
    let rule = normalized.max_trades.as_ref().unwrap();
    assert_eq!(rule.max_per_day, 2.0);
    assert!(rule.pending_change.is_some());
    let mut inp = input();
    inp.fills_today = Some(2);
    assert!(matches!(
        evaluate_locks(Some(&locks), &inp, now),
        LockVerdict::Blocked {
            rule: "maxTrades",
            ..
        }
    ));
}

#[test]
fn invalid_lot_range_blocks_with_shared_message() {
    let locks = locks_from(json!({
        "lotGuard": { "enabled": true, "minLots": 1, "maxLots": 0.5, "unlockRequestedAt": null }
    }));
    let mut inp = input();
    inp.volume_lots = 0.75;
    match evaluate_locks(Some(&locks), &inp, 0) {
        LockVerdict::Blocked { rule, message, .. } => {
            assert_eq!(rule, "lotGuard");
            assert_eq!(
                message,
                "Lot limits are invalid (min above max). Fix them in Trading Locks."
            );
        }
        other => panic!("expected block, got {other:?}"),
    }
}

#[test]
fn unknown_fills_block_while_max_trades_active() {
    let locks = locks_from(json!({
        "maxTrades": { "enabled": true, "maxPerDay": 2, "unlockRequestedAt": null }
    }));
    let mut inp = input();
    inp.fills_today = None;
    match evaluate_locks(Some(&locks), &inp, 0) {
        LockVerdict::Blocked {
            rule,
            message,
            reason,
        } => {
            assert_eq!(rule, "maxTrades");
            assert_eq!(reason, Some("count_unavailable"));
            assert_eq!(
                message,
                "Couldn't confirm today's trade count. Try again in a moment."
            );
        }
        other => panic!("expected block, got {other:?}"),
    }
    // No locks at all → allowed even with unknown fills.
    assert_eq!(
        evaluate_locks(Some(&PortfolioLocks::default()), &inp, 0),
        LockVerdict::Allowed
    );
    assert_eq!(evaluate_locks(None, &inp, 0), LockVerdict::Allowed);
}

#[test]
fn whitelist_and_cooldown_semantics() {
    let now = parse_ts_ms("2026-01-02T10:00:00Z").unwrap();
    let locks = locks_from(json!({
        "pairWhitelist": { "enabled": true, "symbolIds": [1, 2], "unlockRequestedAt": null }
    }));
    let mut inp = input();
    inp.symbol_id = 3.0;
    assert!(matches!(
        evaluate_locks(Some(&locks), &inp, now),
        LockVerdict::Blocked {
            rule: "pairWhitelist",
            ..
        }
    ));
    inp.symbol_id = 1.0;
    assert_eq!(
        evaluate_locks(Some(&locks), &inp, now),
        LockVerdict::Allowed
    );
    // Toggling off starts 24h of *continued* enforcement.
    let cooling = locks_from(json!({
        "pairWhitelist": {
            "enabled": true, "symbolIds": [1],
            "unlockRequestedAt": "2026-01-02T09:00:00Z"
        }
    }));
    inp.symbol_id = 9.0;
    assert!(matches!(
        evaluate_locks(Some(&cooling), &inp, now),
        LockVerdict::Blocked {
            rule: "pairWhitelist",
            ..
        }
    ));
    // After cooldown elapses the rule drops entirely.
    let later = now + LOCK_UNLOCK_COOLDOWN_MS;
    assert_eq!(
        evaluate_locks(Some(&cooling), &inp, later),
        LockVerdict::Allowed
    );
}

#[test]
fn lot_guard_bounds_and_day_keys() {
    let locks = locks_from(json!({
        "lotGuard": { "enabled": true, "minLots": 0.1, "maxLots": 1.0, "unlockRequestedAt": null }
    }));
    let mut inp = input();
    inp.volume_lots = 0.05;
    match evaluate_locks(Some(&locks), &inp, 0) {
        LockVerdict::Blocked { message, .. } => {
            assert_eq!(message, "Lot size 0.05 is outside the allowed range.");
        }
        other => panic!("expected block, got {other:?}"),
    }
    inp.volume_lots = 0.5;
    assert_eq!(evaluate_locks(Some(&locks), &inp, 0), LockVerdict::Allowed);

    // Africa/Johannesburg is UTC+2 year-round: 2026-01-02T22:30Z is already
    // 2026-01-03 local.
    let ts = parse_ts_ms("2026-01-02T22:30:00Z").unwrap();
    assert_eq!(day_key_in_tz(ts, Some("Africa/Johannesburg")), "2026-01-03");
    assert_eq!(short_timezone_name(Some("Africa/Johannesburg"), ts), "SAST");
    assert_eq!(to_lots(0.0), 0.01);
    assert_eq!(to_lots(f64::NAN), 0.01);
    assert_eq!(to_lots(100_000.0), 1.0);
    assert_eq!(to_lots(0.25), 0.25);
}
