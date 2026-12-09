//! Unit tests kept beside the implementation; loaded via `#[path]`.

use super::*;

fn bars_from_closes(closes: &[f64]) -> Vec<Bar> {
    closes
        .iter()
        .enumerate()
        .map(|(index, close)| Bar {
            time: 1_700_000_000 + index as i64 * 3600,
            open: *close,
            high: *close,
            low: *close,
            close: *close,
        })
        .collect()
}

/// Pad the feed so the default start index (20) lands on `tail[0]`.
fn series(tail: &[f64]) -> Vec<Bar> {
    let mut closes = vec![tail.first().copied().unwrap_or(1.0); DEFAULT_START_INDEX];
    closes.extend_from_slice(tail);
    bars_from_closes(&closes)
}

#[test]
fn long_and_short_pnl() {
    let bars = series(&[1.0, 1.1]);
    let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars.clone());
    engine.open_trade(Side::Buy, 0.1).unwrap();
    assert!((engine.calculate_pnl(1.1) - 1000.0).abs() < 1e-9);
    engine.next_bar();
    engine.close_trade().unwrap();
    assert!((engine.balance - 11_000.0).abs() < 1e-9);

    let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars);
    engine.open_trade(Side::Sell, 0.1).unwrap();
    engine.next_bar();
    engine.close_trade().unwrap();
    assert!((engine.balance - 9_000.0).abs() < 1e-9);
}

#[test]
fn equity_updates_on_next_bar() {
    let bars = series(&[1.0, 1.2]);
    let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars);
    engine.open_trade(Side::Buy, 0.1).unwrap();
    assert!((engine.equity - 10_000.0).abs() < 1e-9);
    assert!(engine.next_bar());
    assert!((engine.equity - 12_000.0).abs() < 1e-9);
    assert!(!engine.next_bar());
}

#[test]
fn short_feed_does_not_panic() {
    let mut engine = ReplayEngine::new("EURUSD", 100.0, bars_from_closes(&[1.0]));
    assert_eq!(engine.current_index(), 0);
    assert!(!engine.next_bar());
    engine.open_trade(Side::Buy, 0.1).unwrap();
    engine.close_trade().unwrap();
}

#[test]
fn rejects_double_open_and_empty_close() {
    let mut engine = ReplayEngine::new("EURUSD", 100.0, bars_from_closes(&[1.0]));
    assert_eq!(engine.close_trade(), Err(ReplayError::NoPosition));
    engine.open_trade(Side::Buy, 0.1).unwrap();
    assert_eq!(
        engine.open_trade(Side::Buy, 0.1),
        Err(ReplayError::PositionOpen)
    );
}

#[test]
fn stats_track_wins() {
    let bars = series(&[1.0, 1.1, 1.0, 1.2]);
    let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars);
    engine.open_trade(Side::Buy, 0.1).unwrap();
    engine.next_bar();
    engine.close_trade().unwrap();
    let stats = engine.stats();
    assert_eq!(stats.trades, 1);
    assert_eq!(stats.wins, 1);
    assert_eq!(stats.win_rate, Some(100.0));
}

#[test]
fn empty_feed_reports_no_data() {
    let mut engine = ReplayEngine::new("EURUSD", 100.0, Vec::new());
    assert!(engine.is_empty());
    assert_eq!(engine.open_trade(Side::Buy, 0.1), Err(ReplayError::NoData));
}

#[test]
fn executes_batch_commands() {
    let bars = series(&[1.0, 1.1, 1.2]);
    let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars);
    let warnings = engine.execute_commands("n,b,n,c,q,b");
    assert!(warnings.is_empty());
    assert_eq!(engine.history.len(), 1);
}
