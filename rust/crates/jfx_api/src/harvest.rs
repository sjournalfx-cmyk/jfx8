//! Pure cTrader trendbar helpers (`api/_lib/harvestCore.js`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Broker price scale used by the shared-store decoder (10^5).
pub const CTRADER_PRICE_SCALE: f64 = 100_000.0;

/// One OHLC bar (seconds epoch).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    /// Bar open time, unix seconds.
    pub time: i64,
    /// Open price.
    pub open: f64,
    /// High price.
    pub high: f64,
    /// Low price.
    pub low: f64,
    /// Close price.
    pub close: f64,
}

impl Bar {
    /// Parse from a stored JSON bar object; `None` when any field is non-finite.
    #[must_use]
    pub fn from_json(value: &Value) -> Option<Self> {
        let num = |k: &str| value.get(k).and_then(Value::as_f64);
        let finite = |v: Option<f64>| v.filter(|f| f.is_finite());
        Some(Self {
            time: finite(num("time"))? as i64,
            open: finite(num("open"))?,
            high: finite(num("high"))?,
            low: finite(num("low"))?,
            close: finite(num("close"))?,
        })
    }
}

/// Normalize any broker symbol spelling (`EURUSD` / `eur/usd` / `GBP_JPY`).
#[must_use]
pub fn normalize_symbol(name: &str) -> String {
    name.to_uppercase()
        .chars()
        .filter(|c| *c != '/' && *c != '_')
        .collect()
}

fn round_to(mut value: f64, digits: i32) -> f64 {
    // Mirrors JS Number(v.toFixed(digits)).
    let factor = 10f64.powi(digits);
    value = (value * factor).round() / factor;
    if value == 0.0 {
        value = 0.0; // normalize -0.0
    }
    value
}

/// Decode `ProtoOAGetTrendbarsRes` entries into OHLC candles.
///
/// Prices arrive scaled by 10^5; `low` is absolute, the rest are deltas.
/// `digits` controls display rounding only (the scale is fixed at 10^5,
/// matching `harvestCore.js` — note `candlesHandler.ts` uses 10^digits
/// instead; both behaviours are preserved where they originated).
#[must_use]
pub fn decode_trendbars(bars: &[Value], digits: i32) -> Vec<Bar> {
    let mut candles = Vec::new();
    for bar in bars {
        let (Some(low), Some(d_open), Some(d_high), Some(d_close)) = (
            bar.get("low")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
            bar.get("deltaOpen")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
            bar.get("deltaHigh")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
            bar.get("deltaClose")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
        ) else {
            continue;
        };
        let ts_min = bar.get("utcTimestampInMinutes").and_then(Value::as_f64);
        let time = if let Some(mins) = ts_min.filter(|v| v.is_finite() && *v > 0.0) {
            (mins * 60.0) as i64
        } else {
            let ts_ms = bar
                .get("utcTimestamp")
                .or_else(|| bar.get("timestamp"))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0);
            match ts_ms {
                Some(ms) => (ms / 1000.0).floor() as i64,
                // TS falls back to Date.now()/1000 here; kept for parity.
                None => now_seconds(),
            }
        };
        candles.push(Bar {
            time,
            open: round_to(
                low / CTRADER_PRICE_SCALE + d_open / CTRADER_PRICE_SCALE,
                digits,
            ),
            high: round_to(
                low / CTRADER_PRICE_SCALE + d_high / CTRADER_PRICE_SCALE,
                digits,
            ),
            low: round_to(low / CTRADER_PRICE_SCALE, digits),
            close: round_to(
                low / CTRADER_PRICE_SCALE + d_close / CTRADER_PRICE_SCALE,
                digits,
            ),
        });
    }
    candles.sort_by_key(|b| b.time);
    candles
}

/// Merge two bar lists by open time; the incoming bar wins on overlap.
#[must_use]
pub fn merge_bars(existing: &[Bar], incoming: &[Bar]) -> Vec<Bar> {
    let mut by_time: BTreeMap<i64, Bar> = BTreeMap::new();
    for bar in existing.iter().chain(incoming.iter()) {
        if [bar.time as f64, bar.open, bar.high, bar.low, bar.close]
            .iter()
            .all(|v| v.is_finite())
        {
            by_time.insert(bar.time, bar.clone());
        }
    }
    by_time.into_values().collect()
}

/// Keep at most the newest `max_bars` bars.
#[must_use]
pub fn cap_to_newest(bars: Vec<Bar>, max_bars: usize) -> Vec<Bar> {
    if bars.len() <= max_bars {
        return bars;
    }
    bars[bars.len() - max_bars..].to_vec()
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decode_scales_and_sorts() {
        let bars = vec![
            json!({"low": 108500, "deltaOpen": 10, "deltaHigh": 25, "deltaClose": 20, "utcTimestampInMinutes": 28400000}),
            json!({"low": 108400, "deltaOpen": -5, "deltaHigh": 5, "deltaClose": 0, "utcTimestampInMinutes": 28399940}),
            json!({"low": "bad"}),
        ];
        let decoded = decode_trendbars(&bars, 5);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].time, 1_703_996_400);
        assert!((decoded[1].close - 1.0852).abs() < 1e-9);
        assert!((decoded[1].low - 1.085).abs() < 1e-9);
    }

    #[test]
    fn decode_trendbars_uses_fixed_100000_scale_for_all_symbols() {
        let usdjpy = vec![json!({
            "low": 16179300,
            "deltaOpen": 0,
            "deltaHigh": 3,
            "deltaClose": 500,
            "utcTimestampInMinutes": 28400000
        })];
        let bars = decode_trendbars(&usdjpy, 3);
        assert_eq!(bars.len(), 1);
        assert!((bars[0].low - 161.793).abs() < 1e-9, "{}", bars[0].low);
        assert!(
            (bars[0].close - 161.798).abs() < 1e-9,
            "100x candles bug: close {} should be 161.798",
            bars[0].close
        );
        let xauusd = vec![json!({
            "low": 372000000,
            "deltaOpen": 0,
            "deltaHigh": 500,
            "deltaClose": 5000,
            "utcTimestampInMinutes": 28400000
        })];
        let bars = decode_trendbars(&xauusd, 2);
        assert_eq!(bars.len(), 1);
        assert!((bars[0].low - 3720.0).abs() < 1e-9, "{}", bars[0].low);
        assert!(
            (bars[0].close - 3720.05).abs() < 1e-9,
            "100x candles bug: close {} should be 3720.05",
            bars[0].close
        );
    }

    #[test]
    fn merge_incoming_wins_and_caps() {
        let a = vec![
            Bar {
                time: 1,
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 1.0,
            },
            Bar {
                time: 2,
                open: 2.0,
                high: 2.0,
                low: 2.0,
                close: 2.0,
            },
        ];
        let b = vec![Bar {
            time: 2,
            open: 9.0,
            high: 9.0,
            low: 9.0,
            close: 9.0,
        }];
        let merged = merge_bars(&a, &b);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[1].close, 9.0);
        assert_eq!(cap_to_newest(merged, 1).len(), 1);
        assert_eq!(normalize_symbol("eur/usd"), "EURUSD");
        assert_eq!(normalize_symbol("GBP_JPY"), "GBPJPY");
    }
}
