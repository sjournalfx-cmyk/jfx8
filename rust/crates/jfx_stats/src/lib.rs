#![forbid(unsafe_code)]
//! Pure trade-statistics core for JournalFX — the maths behind
//! `components/Analytics.tsx`, `components/analytics/*` and
//! `components/Dashboard.tsx`, without any React or I/O.
//!
//! Ported functions:
//! - [`calculate_stats`] ← `lib/statsUtils.ts::calculateStats`
//!   (win rate, profit factor, expectancy, drawdown, streaks, daily and
//!   per-pair breakdowns, hold times, planned/realized R);
//! - [`calculate_pnl`], [`calculate_pnl_at_price`], [`get_pip_size`],
//!   [`calculate_risk_reward`], [`get_session_from_time`]
//!   ← `lib/trade-calculations.ts`;
//! - [`dashboard_summary`], [`current_streak`], [`equity_curve`]
//!   ← Dashboard inline memos;
//! - [`drawdown_series_pct`] ← `DrawdownOverTimeWidget` inline memo;
//! - [`momentum_streaks`] ← `MomentumStreakWidget` inline memo;
//! - [`session_breakdown`], [`hourly_breakdown`], [`hourly_ranking`]
//!   ← `SessionWidgets` inline memos (SAST = UTC+02:00 default).
//!
//! Latent TS behaviours are preserved on purpose (sign-based gross sums,
//! `avgWin` including BE profits, `profitFactor = Infinity` vs the
//! Dashboard `"9.9"` cap, drawdown peak starting at 0, daily buckets
//! dropping non-ISO dates); see `migration/phase4-blueprint.md`.
//!
//! The `wasm` module exposes the same API to JavaScript as JSON-string
//! adapters (see `rust/wasm/jfxStats.ts` for the typed wrapper).
//! Non-finite floats serialize as the string sentinels `"__INF__"`,
//! `"__NEG_INF__"` / `"__NAN__"` so `Infinity` profit factors survive
//! JSON; the TS wrapper revives them.
//!
//! ```
//! use jfx_stats::{calculate_stats, TradeInput};
//! let trades: Vec<TradeInput> = serde_json::from_value(serde_json::json!([
//!   {"pair":"EURUSD","assetType":"Forex","date":"2026-04-01","time":"09:00",
//!    "session":"London","direction":"Long","entryPrice":1.1,"stopLoss":1.09,
//!    "takeProfit":1.12,"lots":1,"result":"Win","pnl":200,"rr":2},
//!   {"pair":"EURUSD","assetType":"Forex","date":"2026-04-01","time":"10:00",
//!    "session":"London","direction":"Long","entryPrice":1.1,"stopLoss":1.09,
//!    "takeProfit":1.12,"lots":1,"result":"Loss","pnl":-100,"rr":2},
//! ])).unwrap();
//! let stats = calculate_stats(&trades);
//! assert_eq!(stats.net_profit, 100.0);
//! assert_eq!(stats.win_rate, 50.0);
//! assert_eq!(stats.profit_factor, 2.0);
//! ```

pub mod pnl;
pub mod session;
pub mod stats;
pub mod stats_agg;
pub mod stats_ser;
pub mod summary;
pub mod trade;
pub mod trade_time;
pub mod wasm;

pub use pnl::{
    calculate_pnl, calculate_pnl_at_price, calculate_risk_reward, get_pip_size,
    get_session_from_time, RiskReward,
};
pub use session::{
    get_trade_session, hourly_breakdown, hourly_ranking, sast_hour_from_time, sast_hour_from_trade,
    session_breakdown, HourlyRankingRow, HourlyRow, SessionRow,
};
pub use stats::{calculate_stats, PairExtreme, PairStat, PairStats, TradeStats};
pub use summary::{
    current_streak, dashboard_summary, drawdown_series_pct, equity_curve, momentum_streaks,
    CurrentStreak, DashboardSummary, DrawdownPoint, MomentumStreaks,
};
pub use trade::{
    completed_trades, hold_time_minutes, is_completed, sort_slice_chronologically,
    sort_trades_chronologically, to_finite_number, trade_timestamp_ms, TradeInput,
};

/// Serialize an `f64` keeping non-finite values distinguishable in JSON:
/// finite values stay numbers, infinities/NaN become sentinel strings
/// (`"__INF__"`, `"__NEG_INF__"`, `"__NAN__"`) revived by the TS wrapper.
pub fn ser_f64(v: f64) -> serde_json::Value {
    if v.is_finite() {
        serde_json::json!(v)
    } else if v.is_nan() {
        serde_json::json!("__NAN__")
    } else if v > 0.0 {
        serde_json::json!("__INF__")
    } else {
        serde_json::json!("__NEG_INF__")
    }
}
