//! Dashboard / widget inline maths: quick summary, current streak,
//! equity curve, %-drawdown series, momentum streaks.
//!
//! Sources: `components/Dashboard.tsx:646-692`,
//! `components/analytics/DrawdownOverTimeWidget.tsx:21`,
//! `components/analytics/MomentumStreakWidget.tsx:13`. These operate on
//! the list as passed (no completed-only filtering inside the snippets).

use crate::trade::{sort_slice_chronologically, TradeInput};
use serde::{Serialize, Serializer};

fn js_to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return x.to_string();
    }
    format!("{x:.digits$}")
}

/// Dashboard header stats (`Dashboard.tsx:683`). Quirks preserved:
/// denominator is *all* trades (Pending included), gross is wins/losses
/// only, winRate is `toFixed(1)`-rounded, profitFactor is a **string**
/// capped at `"9.9"` when there is profit and no loss.
#[derive(Debug, Clone)]
pub struct DashboardSummary {
    pub total_pnl: f64,
    pub num_wins: i64,
    pub num_losses: i64,
    pub win_rate: f64,
    pub profit_factor: String,
}

impl Serialize for DashboardSummary {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(5))?;
        m.serialize_entry("totalPnL", &crate::ser_f64(self.total_pnl))?;
        m.serialize_entry("numWins", &self.num_wins)?;
        m.serialize_entry("numLosses", &self.num_losses)?;
        m.serialize_entry("winRate", &crate::ser_f64(self.win_rate))?;
        m.serialize_entry("profitFactor", &self.profit_factor)?;
        m.end()
    }
}

/// `Dashboard.tsx:683` quick-stats memo.
pub fn dashboard_summary(trades: &[TradeInput]) -> DashboardSummary {
    let mut total = 0.0f64;
    let (mut wins, mut losses) = (0i64, 0i64);
    let (mut gross_profit, mut gross_loss_neg) = (0.0f64, 0.0f64);
    for t in trades {
        total += t.pnl();
        match t.result.as_str() {
            "Win" => {
                wins += 1;
                gross_profit += t.pnl();
            }
            "Loss" => {
                losses += 1;
                gross_loss_neg += t.pnl();
            }
            _ => {}
        }
    }
    let win_rate = if !trades.is_empty() {
        js_to_fixed(wins as f64 / trades.len() as f64 * 100.0, 1)
            .parse::<f64>()
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let gross_loss = gross_loss_neg.abs();
    let profit_factor = if gross_loss > 0.0 {
        js_to_fixed(gross_profit / gross_loss, 2)
    } else if gross_profit > 0.0 {
        "9.9".to_string()
    } else {
        "0.00".to_string()
    };
    DashboardSummary {
        total_pnl: total,
        num_wins: wins,
        num_losses: losses,
        win_rate,
        profit_factor,
    }
}

/// `{ count, type }` current streak (`Dashboard.tsx:662`); `None` when the
/// list is empty or the most recent trade is neither Win nor Loss.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrentStreak {
    pub count: i64,
    pub streak_type: String,
}

impl Serialize for CurrentStreak {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("count", &self.count)?;
        m.serialize_entry("type", &self.streak_type)?;
        m.end()
    }
}

/// Walk backwards from the most recent trade (`Dashboard.tsx:662`).
pub fn current_streak(trades: &[TradeInput]) -> Option<CurrentStreak> {
    if trades.is_empty() {
        return None;
    }
    let sorted = sort_slice_chronologically(trades);
    let mut streak_type: Option<String> = None;
    let mut count = 0i64;
    for t in sorted.iter().rev() {
        if t.result != "Win" && t.result != "Loss" {
            break;
        }
        match &streak_type {
            None => {
                streak_type = Some(t.result.clone());
                count = 1;
            }
            Some(cur) if *cur == t.result => count += 1,
            Some(_) => break,
        }
    }
    streak_type.map(|streak_type| CurrentStreak { count, streak_type })
}

/// Equity curve (`Dashboard.tsx:646`): starts at 0, then the cumulative
/// PnL after each chronologically-sorted trade (all trades included).
pub fn equity_curve(trades: &[TradeInput]) -> Vec<f64> {
    let mut curve = Vec::with_capacity(trades.len() + 1);
    curve.push(0.0);
    let mut cumulative = 0.0f64;
    for t in sort_slice_chronologically(trades) {
        cumulative += t.pnl();
        curve.push(cumulative);
    }
    curve
}

/// One point of the %-drawdown widget series.
#[derive(Debug, Clone)]
pub struct DrawdownPoint {
    pub balance: f64,
    pub drawdown: f64,
}

impl Serialize for DrawdownPoint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("balance", &crate::ser_f64(self.balance))?;
        m.serialize_entry("drawdown", &crate::ser_f64(self.drawdown))?;
        m.end()
    }
}

/// `DrawdownOverTimeWidget.tsx:21`: balance walks from `starting_balance`;
/// drawdown% is `(peak-balance)/peak*100` once peak > 0, else 0.
pub fn drawdown_series_pct(trades: &[TradeInput], starting_balance: f64) -> Vec<DrawdownPoint> {
    let mut balance = starting_balance;
    let mut peak = starting_balance;
    sort_slice_chronologically(trades)
        .iter()
        .map(|t| {
            balance += t.pnl();
            if balance > peak {
                peak = balance;
            }
            let drawdown = if peak > 0.0 {
                (peak - balance) / peak * 100.0
            } else {
                0.0
            };
            DrawdownPoint { balance, drawdown }
        })
        .collect()
}

/// Momentum streaks (`MomentumStreakWidget.tsx:13`): consecutive trades
/// sharing a truthy `setupId` *and* result collapse into one group before
/// streak counting; `recent` is the last 12 group results.
#[derive(Debug, Clone)]
pub struct MomentumStreaks {
    pub longest_win: i64,
    pub longest_loss: i64,
    pub current_streak_type: Option<String>,
    pub current_streak_value: i64,
    pub recent: Vec<String>,
}

impl Serialize for MomentumStreaks {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(5))?;
        m.serialize_entry("longestWin", &self.longest_win)?;
        m.serialize_entry("longestLoss", &self.longest_loss)?;
        m.serialize_entry("currentStreakType", &self.current_streak_type)?;
        m.serialize_entry("currentStreakValue", &self.current_streak_value)?;
        m.serialize_entry("recent", &self.recent)?;
        m.end()
    }
}

/// The widget's `useMemo` computation, verbatim semantics.
pub fn momentum_streaks(trades: &[TradeInput]) -> MomentumStreaks {
    let sorted = sort_slice_chronologically(trades);
    let mut grouped: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < sorted.len() {
        let current = sorted[i];
        let setup_id = current.setup_id.as_deref().unwrap_or("");
        if !setup_id.is_empty() {
            let mut count = 1usize;
            while i + count < sorted.len() {
                let next = sorted[i + count];
                if next.setup_id.as_deref() == Some(setup_id) && next.result == current.result {
                    count += 1;
                } else {
                    break;
                }
            }
            grouped.push(current.result.clone());
            i += count;
        } else {
            grouped.push(current.result.clone());
            i += 1;
        }
    }
    let (mut longest_win, mut longest_loss) = (0i64, 0i64);
    let (mut temp_win, mut temp_loss) = (0i64, 0i64);
    for r in &grouped {
        match r.as_str() {
            "Win" => {
                temp_win += 1;
                temp_loss = 0;
                if temp_win > longest_win {
                    longest_win = temp_win;
                }
            }
            "Loss" => {
                temp_loss += 1;
                temp_win = 0;
                if temp_loss > longest_loss {
                    longest_loss = temp_loss;
                }
            }
            _ => {
                temp_win = 0;
                temp_loss = 0;
            }
        }
    }
    let (current_type, current_value) = match grouped.last() {
        None => (None, 0),
        Some(last) => {
            let mut value = 0i64;
            for r in grouped.iter().rev() {
                if r == last {
                    value += 1;
                } else {
                    break;
                }
            }
            (Some(last.clone()), value)
        }
    };
    let recent: Vec<String> = grouped.iter().rev().take(12).rev().cloned().collect();
    MomentumStreaks {
        longest_win,
        longest_loss,
        current_streak_type: current_type,
        current_streak_value: current_value,
        recent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trades(v: serde_json::Value) -> Vec<TradeInput> {
        serde_json::from_value(v).unwrap()
    }
    fn t(date: &str, result: &str, pnl: impl Into<f64>, setup: Option<&str>) -> serde_json::Value {
        let pnl = pnl.into();
        let mut v = json!({"pair":"EURUSD","assetType":"Forex","date":date,"time":"09:00",
            "session":"London","direction":"Long","entryPrice":1.1,"stopLoss":1.09,
            "takeProfit":1.12,"lots":1,"result":result,"pnl":pnl,"rr":2});
        if let Some(s) = setup {
            v["setupId"] = json!(s);
        }
        v
    }

    #[test]
    fn dashboard_pending_in_denominator_and_pf_cap() {
        let v = trades(json!([
            t("2026-04-01", "Win", 100, None),
            t("2026-04-01", "Pending", 999, None),
        ]));
        let s = dashboard_summary(&v);
        assert_eq!(s.total_pnl, 1099.0);
        assert_eq!(s.win_rate, 50.0); // 1 of 2 (Pending counts)
        assert_eq!(s.profit_factor, "9.9");
        let empty = dashboard_summary(&[]);
        assert_eq!(empty.profit_factor, "0.00");
        assert_eq!(empty.win_rate, 0.0);
    }

    #[test]
    fn current_streak_breaks_on_be() {
        let v = trades(json!([
            t("2026-04-01", "Win", 1, None),
            t("2026-04-02", "Win", 1, None),
            t("2026-04-03", "BE", 0, None),
        ]));
        assert_eq!(current_streak(&v), None);
        let v2 = trades(json!([
            t("2026-04-01", "Win", 1, None),
            t("2026-04-02", "Loss", -1, None),
            t("2026-04-03", "Loss", -1, None),
        ]));
        assert_eq!(
            current_streak(&v2),
            Some(CurrentStreak {
                count: 2,
                streak_type: "Loss".into()
            })
        );
    }

    #[test]
    fn equity_and_drawdown_series() {
        let v = trades(json!([
            t("2026-04-01", "Win", 100, None),
            t("2026-04-02", "Loss", -150, None),
        ]));
        assert_eq!(equity_curve(&v), vec![0.0, 100.0, -50.0]);
        let dd = drawdown_series_pct(&v, 1000.0);
        assert_eq!(dd[0].balance, 1100.0);
        assert_eq!(dd[0].drawdown, 0.0);
        assert_eq!(dd[1].balance, 950.0);
        assert!((dd[1].drawdown - (150.0 / 1100.0 * 100.0)).abs() < 1e-12);
    }

    #[test]
    fn momentum_groups_by_setup() {
        let v = trades(json!([
            t("2026-04-01", "Win", 1, Some("A")),
            t("2026-04-01", "Win", 1, Some("A")),
            t("2026-04-01", "Win", 1, Some("A")),
            t("2026-04-01", "Loss", -1, Some("B")),
            t("2026-04-01", "Loss", -1, Some("B")),
        ]));
        let m = momentum_streaks(&v);
        assert_eq!(m.longest_win, 1); // 3 wins collapse to one group
        assert_eq!(m.longest_loss, 1);
        assert_eq!(m.current_streak_type.as_deref(), Some("Loss"));
        assert_eq!(m.current_streak_value, 1);
        assert_eq!(m.recent, vec!["Win".to_string(), "Loss".to_string()]);
    }
}
