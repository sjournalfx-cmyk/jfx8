//! Property tests: invariants that must hold for arbitrary trade lists.
//! No network, no I/O — pure functions only.

use jfx_stats::{calculate_stats, equity_curve, TradeInput};
use proptest::prelude::*;

fn trade(date: &str, time: &str, result: &str, pnl: f64, pair: &str) -> TradeInput {
    TradeInput {
        pair: pair.to_string(),
        asset_type: "Forex".to_string(),
        date: date.to_string(),
        time: time.to_string(),
        session: "London".to_string(),
        direction: "Long".to_string(),
        entry_price: 1.1,
        exit_price: None,
        stop_loss: 1.09,
        take_profit: 1.12,
        lots: 1.0,
        contract_size: None,
        result: result.to_string(),
        pnl,
        commissions: None,
        fees: None,
        swap: None,
        rr: 2.0,
        open_time: None,
        close_time: None,
        setup_id: None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn stats_invariants_hold_for_arbitrary_trades(
        results in proptest::collection::vec(
            prop_oneof![
                Just("Win"), Just("Loss"), Just("BE"), Just("Pending"), Just("Other"),
            ],
            0..40,
        ),
        pnls in proptest::collection::vec(-1000.0f64..1000.0, 0..40),
    ) {
        let n = results.len().min(pnls.len());
        let trades: Vec<TradeInput> = (0..n)
            .map(|i| trade("2026-04-01", "09:00", results[i], pnls[i], "EURUSD"))
            .collect();
        let s = calculate_stats(&trades);
        let completed = trades.iter().filter(|t| t.result != "Pending").count() as i64;
        prop_assert_eq!(s.total_trades, completed);
        prop_assert_eq!(s.num_wins + s.num_losses + s.num_be <= completed, true);
        if completed > 0 {
            prop_assert!(s.win_rate >= 0.0 && s.win_rate <= 100.0);
            prop_assert!((s.net_profit - (s.gross_profit - s.gross_loss)).abs() < 1e-6);
            prop_assert!((s.avg_trade_pnl - s.net_profit / completed as f64).abs() < 1e-9);
        } else {
            prop_assert_eq!(s.net_profit, 0.0);
            prop_assert_eq!(s.win_rate, 0.0);
        }
        if s.gross_loss > 0.0 {
            prop_assert!((s.profit_factor - s.gross_profit / s.gross_loss).abs() < 1e-9);
        }
    }

    #[test]
    fn equity_curve_length_and_endpoint(
        pnls in proptest::collection::vec(-500.0f64..500.0, 0..30),
    ) {
        let trades: Vec<TradeInput> = pnls.iter().enumerate().map(|(i, p)| {
            // Same date; times ascend so chronological == input order.
            trade("2026-04-01", &format!("09:{:02}", i % 60), "Win", *p, "EURUSD")
        }).collect();
        let curve = equity_curve(&trades);
        prop_assert_eq!(curve.len(), trades.len() + 1);
        prop_assert_eq!(curve[0], 0.0);
        let expected_end: f64 = pnls.iter().sum();
        prop_assert!((curve.last().unwrap() - expected_end).abs() < 1e-9);
    }
}
