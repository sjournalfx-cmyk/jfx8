//! Property-based checks for the replay PnL kernel.

use bar_replay::{Bar, ReplayEngine, Side};
use proptest::prelude::*;

fn one_bar(close: f64) -> Vec<Bar> {
    vec![Bar {
        time: 0,
        open: close,
        high: close,
        low: close,
        close,
    }]
}

proptest! {
    #[test]
    fn buy_pnl_follows_price(entry in 0.5f64..2.0, delta in 0.00001f64..1.0) {
        let mut engine = ReplayEngine::new("EURUSD", 10_000.0, one_bar(entry));
        engine.open_trade(Side::Buy, 0.1).unwrap();
        let pnl = engine.calculate_pnl(entry + delta);
        prop_assert!(pnl >= 0.0);
        prop_assert!((pnl - delta * 100_000.0 * 0.1).abs() < 1e-6);
    }

    #[test]
    fn sell_pnl_follows_price(entry in 0.5f64..2.0, delta in 0.00001f64..1.0) {
        let mut engine = ReplayEngine::new("EURUSD", 10_000.0, one_bar(entry));
        engine.open_trade(Side::Sell, 0.1).unwrap();
        let pnl = engine.calculate_pnl(entry - delta);
        prop_assert!(pnl >= 0.0);
        prop_assert!((pnl - delta * 100_000.0 * 0.1).abs() < 1e-6);
    }

    #[test]
    fn closing_at_entry_is_flat(entry in 0.5f64..2.0) {
        let mut engine = ReplayEngine::new("EURUSD", 10_000.0, one_bar(entry));
        engine.open_trade(Side::Buy, 0.1).unwrap();
        engine.close_trade().unwrap();
        prop_assert!((engine.balance - 10_000.0).abs() < 1e-9);
        prop_assert_eq!(engine.history.len(), 1);
    }
}
