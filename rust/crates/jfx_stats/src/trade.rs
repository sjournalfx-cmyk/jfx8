//! Trade input type and JS-compatible coercion helpers.
//!
//! Ported from `lib/analyticsUtils.ts` and the `toFiniteNumber` idiom used
//! throughout `lib/statsUtils.ts` / `lib/trade-calculations.ts`:
//! `Number(value)` then `Number.isFinite(n) ? n : fallback`.

use serde::{Deserialize, Deserializer};

pub use crate::trade_time::{days_from_civil, parse_instant_ms, parse_naive_ms};
use serde_json::Value;

/// JS `Number(value)` for the scalar shapes JSON can carry: numbers pass
/// through, numeric strings parse, `true`→1, `null`→0, anything else→NaN.
pub fn js_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => js_number_str(s),
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}

/// JS `Number(string)`: whitespace-trimmed, `""`→0, hex allowed, else parse.
pub fn js_number_str(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).map_or(f64::NAN, |v| v as f64);
    }
    match t {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ => t.parse::<f64>().unwrap_or(f64::NAN),
    }
}

/// JS `parseFloat(string)`: longest valid numeric prefix, `NaN` if none.
pub fn js_parse_float(s: &str) -> f64 {
    let t = s.trim_start();
    if t.is_empty() {
        return f64::NAN;
    }
    let mut end = 0usize;
    let bytes = t.as_bytes();
    if bytes[end] == b'+' || bytes[end] == b'-' {
        end += 1;
    }
    if t[end..].starts_with("Infinity") {
        return if t.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while end < bytes.len() {
        let c = bytes[end] as char;
        if c.is_ascii_digit() {
            seen_digit = true;
        } else if c == '.' && !seen_dot {
            seen_dot = true;
        } else {
            break;
        }
        end += 1;
    }
    if !seen_digit {
        return f64::NAN;
    }
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut e = end + 1;
        if e < bytes.len() && (bytes[e] == b'+' || bytes[e] == b'-') {
            e += 1;
        }
        let digits_start = e;
        while e < bytes.len() && (bytes[e] as char).is_ascii_digit() {
            e += 1;
        }
        if e > digits_start {
            end = e;
        }
    }
    t[..end].parse::<f64>().unwrap_or(f64::NAN)
}

/// `Number.isFinite(Number(value)) ? Number(value) : fallback` (TS helper).
pub fn to_finite_number(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

fn flex_f64<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(js_number(&Value::deserialize(deserializer)?))
}

fn flex_opt_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(js_number(&v))),
    }
}

/// The subset of the TS `Trade` interface (`types.ts:102`) the statistics
/// maths reads. Extra JSON fields are ignored, exactly as in TS.
///
/// Numeric fields store the raw JS-`Number()` coercion (NaN when absent or
/// non-numeric); call sites apply `to_finite_number` with the same fallbacks
/// as the TS originals. `null` costs accrue as `|| 0` in TS.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TradeInput {
    #[serde(default)]
    pub pair: String,
    #[serde(default, rename = "assetType")]
    pub asset_type: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub direction: String,
    #[serde(default, deserialize_with = "flex_f64", rename = "entryPrice")]
    pub entry_price: f64,
    #[serde(default, deserialize_with = "flex_opt_f64", rename = "exitPrice")]
    pub exit_price: Option<f64>,
    #[serde(default, deserialize_with = "flex_f64", rename = "stopLoss")]
    pub stop_loss: f64,
    #[serde(default, deserialize_with = "flex_f64", rename = "takeProfit")]
    pub take_profit: f64,
    #[serde(default, deserialize_with = "flex_f64")]
    pub lots: f64,
    #[serde(default, deserialize_with = "flex_opt_f64", rename = "contractSize")]
    pub contract_size: Option<f64>,
    #[serde(default)]
    pub result: String,
    #[serde(default, deserialize_with = "flex_f64")]
    pub pnl: f64,
    #[serde(default, deserialize_with = "flex_opt_f64")]
    pub commissions: Option<f64>,
    #[serde(default, deserialize_with = "flex_opt_f64")]
    pub fees: Option<f64>,
    #[serde(default, deserialize_with = "flex_opt_f64")]
    pub swap: Option<f64>,
    #[serde(default, deserialize_with = "flex_f64")]
    pub rr: f64,
    #[serde(default, rename = "openTime")]
    pub open_time: Option<String>,
    #[serde(default, rename = "closeTime")]
    pub close_time: Option<String>,
    #[serde(default, rename = "setupId")]
    pub setup_id: Option<String>,
}

impl TradeInput {
    /// `toFiniteNumber(t.pnl, 0)` as used across the TS stats code.
    pub fn pnl(&self) -> f64 {
        to_finite_number(self.pnl, 0.0)
    }
    /// `(t.commissions || 0)` semantics: absent/null/NaN/0 → 0.
    pub fn commissions_or_zero(&self) -> f64 {
        js_or_zero(self.commissions)
    }
    /// `(t.fees || 0)` semantics.
    pub fn fees_or_zero(&self) -> f64 {
        js_or_zero(self.fees)
    }
    /// `(t.swap || 0)` semantics.
    pub fn swap_or_zero(&self) -> f64 {
        js_or_zero(self.swap)
    }
}

fn js_or_zero(v: Option<f64>) -> f64 {
    match v {
        Some(x) if x != 0.0 && x.is_finite() => x,
        Some(x) if x.is_infinite() => x,
        _ => 0.0,
    }
}

/// `trade.result !== 'Pending'` (`lib/analyticsUtils.ts:3`).
pub fn is_completed(trade: &TradeInput) -> bool {
    trade.result != "Pending"
}

/// Completed trades, input order preserved (`getCompletedTrades`).
pub fn completed_trades(trades: &[TradeInput]) -> Vec<&TradeInput> {
    trades.iter().filter(|t| is_completed(t)).collect()
}

/// `getTradeTimestamp`: `` new Date(`${date}T${time || '00:00'}`) ``, NaN→0.
///
/// The TS parses in *local* time; epoch values therefore shift by the host
/// offset, but the *ordering* of valid local timestamps is identical to the
/// UTC-civil ordering computed here. Invalid dates map to 0, as in TS.
pub fn trade_timestamp_ms(trade: &TradeInput) -> i64 {
    let time = if trade.time.is_empty() {
        "00:00"
    } else {
        trade.time.as_str()
    };
    parse_naive_ms(&trade.date, time).unwrap_or(0)
}

/// `sortTradesChronologically`: stable ascending sort by trade timestamp.
pub fn sort_trades_chronologically<'a>(trades: &[&'a TradeInput]) -> Vec<&'a TradeInput> {
    let mut sorted: Vec<&TradeInput> = trades.to_vec();
    sorted.sort_by_key(|t| trade_timestamp_ms(t));
    sorted
}

/// `sortTradesChronologically` over an owned slice (Dashboard/Momentum use).
pub fn sort_slice_chronologically(trades: &[TradeInput]) -> Vec<&TradeInput> {
    let refs: Vec<&TradeInput> = trades.iter().collect();
    sort_trades_chronologically(&refs)
}

/// `safeDateKey`: only `^\d{4}-\d{2}-\d{2}$` strings qualify (no validity
/// check beyond shape — `2026-99-99` passes, exactly as in TS).
pub fn safe_date_key(date: &str) -> Option<&str> {
    let b = date.as_bytes();
    let ok = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if ok {
        Some(date)
    } else {
        None
    }
}

/// Hold time in minutes, `statsUtils.ts:60` semantics: both timestamps
/// present and parsing to finite instants → `(end-start)/60000` (negative
/// allowed); otherwise `None`.
pub fn hold_time_minutes(trade: &TradeInput) -> Option<f64> {
    let open = trade.open_time.as_deref()?;
    let close = trade.close_time.as_deref()?;
    let (start, _) = parse_instant_ms(open)?;
    let (end, _) = parse_instant_ms(close)?;
    let minutes = (end - start) as f64 / 60_000.0;
    if minutes.is_finite() {
        Some(minutes)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(date: &str, time: &str) -> TradeInput {
        TradeInput {
            date: date.into(),
            time: time.into(),
            ..Default::default()
        }
    }

    #[test]
    fn timestamp_orders_chronologically() {
        let a = trade("2026-04-01", "09:00");
        let b = trade("2026-04-01", "08:00");
        let c = trade("2026-03-31", "23:00");
        let input = [a, b, c];
        let sorted = sort_slice_chronologically(&input);
        assert_eq!(sorted[0].date, "2026-03-31");
        assert_eq!(sorted[1].time, "08:00");
    }

    #[test]
    fn invalid_date_maps_to_zero() {
        assert_eq!(trade_timestamp_ms(&trade("2026-13-01", "09:00")), 0);
        assert_eq!(trade_timestamp_ms(&trade("garbage", "")), 0);
        assert_eq!(
            trade_timestamp_ms(&trade("2026-02-29", "00:00")),
            0,
            "2026 is not a leap year"
        );
        assert_ne!(trade_timestamp_ms(&trade("2028-02-29", "00:00")), 0);
    }

    #[test]
    fn js_number_semantics() {
        assert_eq!(js_number_str(""), 0.0);
        assert_eq!(js_number_str(" 12.5 "), 12.5);
        assert_eq!(js_number_str("0x10"), 16.0);
        assert!(js_number_str("abc").is_nan());
        assert_eq!(js_parse_float("1.25abc"), 1.25);
        assert!(js_parse_float("abc").is_nan());
        assert_eq!(js_parse_float("-.5e2x"), -50.0);
    }

    #[test]
    fn safe_date_key_shape_only() {
        assert_eq!(safe_date_key("2026-04-01"), Some("2026-04-01"));
        assert_eq!(safe_date_key("2026-99-99"), Some("2026-99-99"));
        assert_eq!(safe_date_key("2026-4-1"), None);
        assert_eq!(safe_date_key(""), None);
    }

    #[test]
    fn instant_parsing_handles_z_and_offsets() {
        let (z, _) = parse_instant_ms("2026-04-01T09:00:00Z").unwrap();
        let (plus2, _) = parse_instant_ms("2026-04-01T11:00:00+02:00").unwrap();
        assert_eq!(z, plus2);
        let (naive, _) = parse_instant_ms("2026-04-01T09:00").unwrap();
        assert_eq!(naive, z);
    }
}
