//! Session / hourly breakdowns (`SessionWidgets.tsx` inline maths +
//! `lib/timeUtils.ts` SAST hour extraction, default tz Africa/Johannesburg
//! = fixed UTC+02:00).
//!
//! These helpers operate on the trade list *as passed* (the widgets do not
//! filter Pending themselves; callers pass completed trades).

use crate::trade::{parse_instant_ms, TradeInput};
use serde::{Serialize, Serializer};

/// SAST offset for the default analytics timezone (no DST in South Africa).
pub const SAST_OFFSET_MINUTES: i64 = 120;

fn civil_hour(ms: i64) -> i64 {
    let secs = ms.div_euclid(1000);
    secs.rem_euclid(86_400).div_euclid(3600)
}

/// `getSastHourFromTime` for the default SAST timezone:
/// - time-only `H:MM[:SS]` → the literal hour (may exceed 23);
/// - naive datetime → literal hour (parsed and re-read in the same tz);
/// - `Z`/`±HH:MM` datetime → that instant read at UTC+02:00;
/// - anything else → `None`.
pub fn sast_hour_from_time(value: &str) -> Option<i64> {
    if value.is_empty() {
        return None;
    }
    if is_time_only(value) {
        let hour: i64 = value.split(':').next()?.parse().ok()?;
        return Some(hour);
    }
    let (ms, offset) = parse_instant_ms(value)?;
    if !value.contains(['T', ' ']) {
        // Date-only: JS `new Date("YYYY-MM-DD")` is UTC midnight, which
        // formats in SAST as 02:00 — not the literal (naive) hour 0.
        let valid = crate::trade::parse_naive_ms(value, "").is_some();
        if valid {
            return Some(civil_hour(ms + SAST_OFFSET_MINUTES * 60_000));
        }
        return None;
    }
    if offset == 0 && !has_tz_suffix(value) {
        // Naive: JS parses in tz and formats back in tz → literal hour.
        return Some(civil_hour(ms));
    }
    Some(civil_hour(ms + SAST_OFFSET_MINUTES * 60_000))
}

fn has_tz_suffix(v: &str) -> bool {
    let v = v.trim();
    if v.ends_with('Z') {
        return true;
    }
    // ±HH:MM (or ±HHMM) after the time separator.
    match v.find(['T', ' ']) {
        Some(sep) => {
            let rest = &v[sep + 1..];
            rest.bytes().any(|b| b == b'+') || rest.char_indices().any(|(i, c)| c == '-' && i > 0)
        }
        None => false,
    }
}

fn is_time_only(value: &str) -> bool {
    // /^\d{1,2}:\d{2}(:\d{2})?$/
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    let digits = |s: &str, lo: usize, hi: usize| {
        s.len() >= lo && s.len() <= hi && s.bytes().all(|b| b.is_ascii_digit())
    };
    digits(parts[0], 1, 2) && digits(parts[1], 2, 2) && (parts.len() == 2 || digits(parts[2], 2, 2))
}

/// `getSastHourFromTrade`: openTime → time → `dateTtime` → closeTime.
pub fn sast_hour_from_trade(trade: &TradeInput) -> Option<i64> {
    if let Some(open) = &trade.open_time {
        if let Some(h) = sast_hour_from_time(open) {
            return Some(h);
        }
    }
    if let Some(h) = sast_hour_from_time(&trade.time) {
        return Some(h);
    }
    if !trade.date.is_empty() && !trade.time.is_empty() {
        let combined = format!("{}T{}", trade.date, trade.time);
        if let Some(h) = sast_hour_from_time(&combined) {
            return Some(h);
        }
    }
    if let Some(close) = &trade.close_time {
        if let Some(h) = sast_hour_from_time(close) {
            return Some(h);
        }
    }
    None
}

/// `getTradeSession`: explicit session string (unless `'Session'`) else the
/// SAST-hour bucket, else `'Unknown'`.
pub fn get_trade_session(trade: &TradeInput) -> String {
    if !trade.session.is_empty() && trade.session != "Session" {
        return trade.session.clone();
    }
    match sast_hour_from_trade(trade) {
        None => "Unknown".to_string(),
        Some(h) if h < 9 => "Asian".to_string(),
        Some(h) if h < 15 => "London".to_string(),
        Some(h) if h < 18 => "Overlap".to_string(),
        Some(_) => "New York".to_string(),
    }
}

fn bucket_for(session: &str) -> &'static str {
    let low = session.to_lowercase();
    if low.contains("asia") || low.contains("tokyo") || low.contains("sydney") {
        "Asian"
    } else if low.contains("london") {
        "London"
    } else if low.contains("overlap") {
        "Overlap"
    } else if low.contains("york") {
        "New York"
    } else {
        // TS default key is 'New York' (also catches 'Unknown').
        "New York"
    }
}

/// One row of `MarketSessionWidget` data.
#[derive(Debug, Clone)]
pub struct SessionRow {
    pub name: String,
    pub pnl: f64,
    pub win_rate: f64,
    pub count: i64,
}

impl Serialize for SessionRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(4))?;
        m.serialize_entry("name", &self.name)?;
        m.serialize_entry("pnl", &crate::ser_f64(self.pnl))?;
        m.serialize_entry("winRate", &crate::ser_f64(self.win_rate))?;
        m.serialize_entry("count", &self.count)?;
        m.end()
    }
}

/// `MarketSessionWidget` aggregation: fixed Asian/London/Overlap/New York
/// rows (zero-filled), regex-bucketed by session label.
pub fn session_breakdown(trades: &[TradeInput]) -> Vec<SessionRow> {
    const NAMES: [&str; 4] = ["Asian", "London", "Overlap", "New York"];
    let mut acc = [(0.0f64, 0i64, 0i64); 4]; // (pnl, wins, count)
    for t in trades {
        let key = bucket_for(&get_trade_session(t));
        let idx = NAMES.iter().position(|n| *n == key).unwrap();
        acc[idx].0 += t.pnl();
        acc[idx].2 += 1;
        if t.result == "Win" {
            acc[idx].1 += 1;
        }
    }
    NAMES
        .iter()
        .zip(acc.iter())
        .map(|(name, (pnl, wins, count))| SessionRow {
            name: (*name).to_string(),
            pnl: *pnl,
            win_rate: if *count > 0 {
                *wins as f64 / *count as f64 * 100.0
            } else {
                0.0
            },
            count: *count,
        })
        .collect()
}

/// `calculateHoldMinutes` (SessionWidgets): both instants parse and
/// `end > start`, else `None` (stricter than the statsUtils variant).
pub fn hold_minutes_strict(trade: &TradeInput) -> Option<f64> {
    let open = trade.open_time.as_deref()?;
    let close = trade.close_time.as_deref()?;
    let (start, _) = parse_instant_ms(open)?;
    let (end, _) = parse_instant_ms(close)?;
    if end <= start {
        return None;
    }
    Some((end - start) as f64 / 60_000.0)
}

#[derive(Debug, Default, Clone, Copy)]
struct HourAcc {
    pnl: f64,
    count: i64,
    wins: i64,
    hold_sum: f64,
    hold_count: i64,
}

fn hourly_acc(trades: &[TradeInput]) -> [HourAcc; 24] {
    let mut acc = [HourAcc::default(); 24];
    for t in trades {
        if let Some(h) = sast_hour_from_trade(t) {
            // TS: stats[hour] with hour>23 is undefined and throws. The
            // port guards instead — the one deliberate divergence here.
            if (0..24).contains(&h) {
                let a = &mut acc[h as usize];
                a.pnl += t.pnl();
                a.count += 1;
                if t.result == "Win" {
                    a.wins += 1;
                }
                if let Some(hm) = hold_minutes_strict(t) {
                    a.hold_sum += hm;
                    a.hold_count += 1;
                }
            }
        }
    }
    acc
}

/// One row of `HourlyPerformanceWidget` main data (count > 0 only).
#[derive(Debug, Clone)]
pub struct HourlyRow {
    pub hour: i64,
    pub label: String,
    pub pnl: f64,
    pub count: i64,
    pub avg_hold_minutes: f64,
}

impl Serialize for HourlyRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(5))?;
        m.serialize_entry("hour", &self.hour)?;
        m.serialize_entry("label", &self.label)?;
        m.serialize_entry("pnl", &crate::ser_f64(self.pnl))?;
        m.serialize_entry("count", &self.count)?;
        m.serialize_entry("avgHoldMinutes", &crate::ser_f64(self.avg_hold_minutes))?;
        m.end()
    }
}

/// Hourly rows (hours with trades, ascending — TS numeric-key order).
pub fn hourly_breakdown(trades: &[TradeInput]) -> Vec<HourlyRow> {
    let acc = hourly_acc(trades);
    acc.iter()
        .enumerate()
        .filter(|(_, a)| a.count > 0)
        .map(|(h, a)| HourlyRow {
            hour: h as i64,
            label: format!("{h}:00"),
            pnl: a.pnl,
            count: a.count,
            avg_hold_minutes: if a.hold_count > 0 {
                a.hold_sum / a.hold_count as f64
            } else {
                0.0
            },
        })
        .collect()
}

/// One row of the widget's `rankingData` (count ≥ 3), sorted by winRate
/// desc, then avgPnL desc, then count desc (best hour first).
#[derive(Debug, Clone)]
pub struct HourlyRankingRow {
    pub hour: i64,
    pub label: String,
    pub count: i64,
    pub wins: i64,
    pub win_rate: f64,
    pub avg_hold_minutes: f64,
    pub avg_pnl: f64,
}

impl Serialize for HourlyRankingRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(7))?;
        m.serialize_entry("hour", &self.hour)?;
        m.serialize_entry("label", &self.label)?;
        m.serialize_entry("count", &self.count)?;
        m.serialize_entry("wins", &self.wins)?;
        m.serialize_entry("winRate", &crate::ser_f64(self.win_rate))?;
        m.serialize_entry("avgHoldMinutes", &crate::ser_f64(self.avg_hold_minutes))?;
        m.serialize_entry("avgPnL", &crate::ser_f64(self.avg_pnl))?;
        m.end()
    }
}

/// Ranking rows exactly as the widget computes them (worst hour in TS is
/// the same list re-sorted ascending by the same keys — derivable by the
/// caller; `best` is element 0 here).
pub fn hourly_ranking(trades: &[TradeInput]) -> Vec<HourlyRankingRow> {
    let acc = hourly_acc(trades);
    let mut rows: Vec<HourlyRankingRow> = acc
        .iter()
        .enumerate()
        .filter(|(_, a)| a.count >= 3)
        .map(|(h, a)| HourlyRankingRow {
            hour: h as i64,
            label: format!("{h}:00"),
            count: a.count,
            wins: a.wins,
            win_rate: if a.count > 0 {
                a.wins as f64 / a.count as f64 * 100.0
            } else {
                0.0
            },
            avg_hold_minutes: if a.hold_count > 0 {
                a.hold_sum / a.hold_count as f64
            } else {
                0.0
            },
            avg_pnl: if a.count > 0 {
                a.pnl / a.count as f64
            } else {
                0.0
            },
        })
        .collect();
    rows.sort_by(|a, b| {
        b.win_rate
            .total_cmp(&a.win_rate)
            .then_with(|| b.avg_pnl.total_cmp(&a.avg_pnl))
            .then_with(|| b.count.cmp(&a.count))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trades(v: serde_json::Value) -> Vec<TradeInput> {
        serde_json::from_value(v).unwrap()
    }
    fn t(session: &str, time: &str, result: &str, pnl: impl Into<f64>) -> serde_json::Value {
        let pnl = pnl.into();
        json!({"pair":"EURUSD","assetType":"Forex","date":"2026-04-01","time":time,
               "session":session,"direction":"Long","entryPrice":1.1,"stopLoss":1.09,
               "takeProfit":1.12,"lots":1,"result":result,"pnl":pnl,"rr":2})
    }

    #[test]
    fn sast_hours() {
        assert_eq!(sast_hour_from_time("09:30"), Some(9));
        assert_eq!(sast_hour_from_time("2026-04-01T09:30"), Some(9));
        assert_eq!(sast_hour_from_time("2026-04-01T11:30:00+02:00"), Some(11));
        assert_eq!(sast_hour_from_time("2026-04-01T09:30:00Z"), Some(11));
        assert_eq!(sast_hour_from_time("2026-04-01T01:30:00-05:00"), Some(8));
        assert_eq!(sast_hour_from_time("2026-04-01"), Some(2)); // date-only = UTC midnight -> SAST
        assert_eq!(sast_hour_from_time(""), None);
        assert_eq!(sast_hour_from_time("2026-13-01T09:30"), None);
    }

    #[test]
    fn session_buckets_and_defaults() {
        let v = trades(json!([
            t("Tokyo Session", "03:00", "Win", 10),
            t("London", "10:00", "Loss", -5),
            t("London/NY Overlap", "16:00", "Win", 20),
            t("New York Session", "20:00", "Win", 30),
            t("Session", "02:00", "Loss", -1), // falls back to hour -> Asian
            t("", "25:00", "Win", 7),          // hour 25 -> NY bucket (>=18)
        ]));
        let rows = session_breakdown(&v);
        assert_eq!(rows[0].name, "Asian");
        assert_eq!(rows[0].count, 2);
        assert_eq!(rows[0].pnl, 9.0);
        // TS regex order checks London before Overlap, so
        // "London/NY Overlap" lands in the London bucket, not Overlap.
        assert_eq!(rows[1].count, 2);
        assert_eq!(rows[2].count, 0);
        assert_eq!(rows[3].count, 2); // NY explicit + hour-25 fallback
        assert_eq!(rows[0].win_rate, 50.0);
    }

    #[test]
    fn hourly_counts_and_ranking() {
        let v = trades(json!([
            t("London", "09:15", "Win", 100),
            t("London", "09:45", "Win", 50),
            t("London", "09:05", "Loss", -20),
            t("London", "10:00", "Win", 5),
        ]));
        let rows = hourly_breakdown(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].hour, 9);
        assert_eq!(rows[0].count, 3);
        assert_eq!(rows[0].pnl, 130.0);
        let rank = hourly_ranking(&v);
        assert_eq!(rank.len(), 1);
        assert_eq!(rank[0].hour, 9);
        assert!(rank[0].win_rate > 66.6 && rank[0].win_rate < 66.7);
    }
}
