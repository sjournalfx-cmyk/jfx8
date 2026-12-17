//! Rendering of replay summaries for humans and parity checking.
//!
//! The text format is byte-for-byte compatible with the offline Python parity
//! harness (`rust/fixtures/py_bar_replay_harness.py`) so `parity.sh` can diff
//! the two outputs directly.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::engine::{Position, ReplayEngine, Side, Trade};

fn round(value: f64, decimals: u32) -> f64 {
    let factor = 10_f64.powi(decimals as i32);
    (value * factor).round() / factor
}

/// Format Unix seconds as `YYYY-MM-DD HH:MM:SS` (UTC, naive).
#[must_use]
pub fn format_time(epoch: i64) -> String {
    DateTime::<Utc>::from_timestamp(epoch, 0)
        .map(|time| time.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| epoch.to_string())
}

fn trade_json(trade: &Trade) -> Value {
    json!({
        "type": trade.side.as_str(),
        "entry_price": round(trade.entry_price, 5),
        "lots": trade.lots,
        "entry_time": format_time(trade.entry_time),
        "exit_price": round(trade.exit_price, 5),
        "exit_time": format_time(trade.exit_time),
        "pnl": round(trade.pnl, 2),
    })
}

fn position_json(position: &Position) -> Value {
    json!({
        "type": position.side.as_str(),
        "entry_price": round(position.entry_price, 5),
        "lots": position.lots,
        "entry_time": format_time(position.entry_time),
    })
}

/// Render the machine-readable text summary used by `parity.sh`.
#[must_use]
pub fn render_text(engine: &ReplayEngine) -> String {
    let mut lines = vec![
        format!("initial_balance={:.2}", round(engine.initial_balance, 2)),
        format!("final_balance={:.2}", round(engine.balance, 2)),
        format!("equity={:.2}", round(engine.equity, 2)),
        format!("trades={}", engine.history.len()),
    ];
    for trade in &engine.history {
        lines.push(format!(
            "trade={}|entry={:.5}|lots={:.2}|entry_time={}|exit={:.5}|exit_time={}|pnl={:.2}",
            trade.side.as_str(),
            trade.entry_price,
            trade.lots,
            format_time(trade.entry_time),
            trade.exit_price,
            format_time(trade.exit_time),
            round(trade.pnl, 2)
        ));
    }
    match &engine.position {
        None => lines.push("open=NONE".to_string()),
        Some(position) => lines.push(format!(
            "open={}|entry={:.5}|lots={:.2}|entry_time={}",
            position.side.as_str(),
            position.entry_price,
            position.lots,
            format_time(position.entry_time)
        )),
    }
    lines.join("\n") + "\n"
}

/// Render a JSON summary with the same fields as the Python harness.
#[must_use]
pub fn render_json(engine: &ReplayEngine) -> Value {
    let trades = engine.history.iter().map(trade_json).collect::<Vec<_>>();
    let open_position = engine.position.as_ref().map_or(Value::Null, position_json);
    json!({
        "initial_balance": round(engine.initial_balance, 2),
        "final_balance": round(engine.balance, 2),
        "equity": round(engine.equity, 2),
        "trades": trades,
        "open_position": open_position,
    })
}

/// Render a short label for the status line.
#[must_use]
pub fn position_label(engine: &ReplayEngine) -> String {
    match &engine.position {
        None => "FLAT".to_string(),
        Some(position) => format!("{} @ {}", position.side.as_str(), position.entry_price),
    }
}

/// Side label used by the interactive prompt.
#[must_use]
pub fn side_label(side: Side) -> &'static str {
    side.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bars::Bar;
    use crate::engine::ReplayEngine;

    fn engine() -> ReplayEngine {
        let mut closes = vec![1.1005; crate::engine::DEFAULT_START_INDEX];
        closes.extend_from_slice(&[1.1005, 1.1105, 1.1205]);
        let bars = closes
            .iter()
            .enumerate()
            .map(|(index, close)| Bar {
                time: 1_704_067_200 + index as i64 * 3600,
                open: *close,
                high: *close,
                low: *close,
                close: *close,
            })
            .collect();
        ReplayEngine::new("EURUSD", 10_000.0, bars)
    }

    #[test]
    fn text_summary_matches_expected_shape() {
        let mut engine = engine();
        engine.execute_batch("b,n,c,q", 0.1);
        let text = render_text(&engine);
        assert!(text.contains("initial_balance=10000.00"));
        assert!(text.contains("final_balance=10100.00"));
        assert!(text.contains("trade=BUY|entry=1.10050|lots=0.10"));
        assert!(text.contains("open=NONE"));
    }

    #[test]
    fn json_summary_is_structured() {
        let engine = engine();
        let value = render_json(&engine);
        assert_eq!(value["trades"].as_array().unwrap().len(), 0);
        assert_eq!(value["open_position"], Value::Null);
    }

    #[test]
    fn formats_epoch() {
        assert_eq!(format_time(1_704_067_200), "2024-01-01 00:00:00");
    }
}
