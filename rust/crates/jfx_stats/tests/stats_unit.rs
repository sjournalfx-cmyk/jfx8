//! Unit tests for `calculate_stats` (moved out of `stats.rs` for the
//! <=400 LOC/file rule). The first three cases mirror
//! `lib/statsUtils.test.ts` verbatim.

use jfx_stats::{calculate_stats, TradeInput};

use serde_json::json;

fn trades(v: serde_json::Value) -> Vec<TradeInput> {
    serde_json::from_value(v).unwrap()
}
fn base(id: i64, result: &str, pnl: impl Into<f64>) -> serde_json::Value {
    let pnl = pnl.into();
    json!({"id": id, "pair":"EURUSD","assetType":"Forex","date":"2026-04-01",
               "time":"09:00","session":"London","direction":"Long","entryPrice":1.1,
               "stopLoss":1.09,"takeProfit":1.12,"lots":1,"result":result,"pnl":pnl,"rr":2})
}

// The three cases from lib/statsUtils.test.ts, verbatim expectations.
#[test]
fn ts_test_pending_ignored() {
    let s = calculate_stats(&trades(json!([
        base(1, "Win", 150),
        base(2, "Loss", -50),
        base(3, "Pending", 999)
    ])));
    assert_eq!(s.total_trades, 2);
    assert_eq!(s.open_trades, 1);
    assert_eq!(s.net_profit, 100.0);
    assert_eq!(s.win_rate, 50.0);
}

#[test]
fn ts_test_sign_based_gross() {
    let s = calculate_stats(&trades(json!([
        base(1, "Win", 200),
        base(2, "BE", -10),
        base(3, "Loss", -40)
    ])));
    assert_eq!(s.gross_profit, 200.0);
    assert_eq!(s.gross_loss, 50.0);
    assert_eq!(s.net_profit, 150.0);
    assert_eq!(s.num_be, 1);
}

#[test]
fn ts_test_infinite_profit_factor() {
    let s = calculate_stats(&trades(json!([base(1, "Win", 100), base(2, "Win", 80)])));
    assert_eq!(s.profit_factor, f64::INFINITY);
}

#[test]
fn empty_input_is_zeroes() {
    let s = calculate_stats(&[]);
    assert_eq!(s.total_trades, 0);
    assert_eq!(s.net_profit, 0.0);
    assert_eq!(s.profit_factor, 0.0);
    assert!(s.best_pair.is_none() && s.worst_pair.is_none());
    assert_eq!(s.largest_profit, 0.0);
    assert_eq!(s.largest_loss, 0.0);
}

#[test]
fn streaks_and_drawdown_chronological() {
    let t = |date: &str, result: &str, pnl: f64| {
        let mut v = base(0, result, pnl);
        v["date"] = json!(date);
        v
    };
    let s = calculate_stats(&trades(json!([
        t("2026-04-03", "Loss", -100.0),
        t("2026-04-01", "Win", 50.0),
        t("2026-04-02", "Win", 50.0),
        t("2026-04-04", "Loss", -30.0),
    ])));
    assert_eq!(s.max_consecutive_wins, 2);
    assert_eq!(s.max_consecutive_losses, 2);
    // equity: 50,100,0,-30 peak 100 -> dd 0,0,100,130
    assert_eq!(s.max_drawdown, 130.0);
    assert!((s.avg_drawdown - 115.0).abs() < 1e-9); // (100+130)/2
}
