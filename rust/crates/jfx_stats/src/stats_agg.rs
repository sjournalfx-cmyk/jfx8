//! Daily-bucket aggregates and pair extremes for `calculate_stats`
//! (split out of `stats.rs` for the <=400 LOC/file rule).

use crate::stats::{PairExtreme, PairStat};
use std::collections::BTreeMap;

/// (winningDays, losingDays, breakevenDays, avgDailyPnL, avgWinningDay,
/// avgLosingDay, largestWinDay, largestLossDay, maxConsecutiveWinDays,
/// maxConsecutiveLossDays, totalTradingDays) — TS insertion-order sums,
/// streaks over lexicographically sorted dates.
#[allow(clippy::type_complexity)]
pub fn daily_aggregates(
    daily_values: &[f64],
    daily_map: &BTreeMap<&str, usize>,
    daily_order: &[String],
    net_profit: f64,
) -> (i64, i64, i64, f64, f64, f64, f64, f64, i64, i64, i64) {
    let (mut winning_days, mut losing_days, mut breakeven_days) = (0i64, 0i64, 0i64);
    let (mut win_day_sum, mut lose_day_sum) = (0.0f64, 0.0f64);
    let (mut largest_win_day, mut largest_loss_day) = (0.0f64, 0.0f64);
    for &p in daily_values {
        if p > 0.0 {
            winning_days += 1;
            win_day_sum += p;
            if p > largest_win_day {
                largest_win_day = p;
            }
        } else if p < 0.0 {
            losing_days += 1;
            lose_day_sum += p;
            if p < largest_loss_day {
                largest_loss_day = p;
            }
        } else {
            breakeven_days += 1;
        }
    }
    let ndays = daily_values.len() as i64;
    let avg_daily_pnl = if ndays > 0 {
        net_profit / ndays as f64
    } else {
        0.0
    };
    let avg_winning_day = if winning_days > 0 {
        win_day_sum / winning_days as f64
    } else {
        0.0
    };
    let avg_losing_day = if losing_days > 0 {
        (lose_day_sum / losing_days as f64).abs()
    } else {
        0.0
    };

    let mut sorted_dates: Vec<&str> = daily_order.iter().map(String::as_str).collect();
    sorted_dates.sort_unstable();
    let (mut max_win_days, mut max_loss_days) = (0i64, 0i64);
    let (mut cur_win_days, mut cur_loss_days) = (0i64, 0i64);
    for date in sorted_dates {
        let pnl = daily_values[daily_map[date]];
        if pnl > 0.0 {
            cur_win_days += 1;
            cur_loss_days = 0;
            if cur_win_days > max_win_days {
                max_win_days = cur_win_days;
            }
        } else if pnl < 0.0 {
            cur_loss_days += 1;
            cur_win_days = 0;
            if cur_loss_days > max_loss_days {
                max_loss_days = cur_loss_days;
            }
        } else {
            cur_win_days = 0;
            cur_loss_days = 0;
        }
    }

    (
        winning_days,
        losing_days,
        breakeven_days,
        avg_daily_pnl,
        avg_winning_day,
        avg_losing_day,
        largest_win_day,
        largest_loss_day,
        max_win_days,
        max_loss_days,
        ndays,
    )
}

pub fn pair_extremes(pairs: &[(String, PairStat)]) -> (Option<PairExtreme>, Option<PairExtreme>) {
    let mut by_pnl: Vec<&(String, PairStat)> = pairs.iter().collect();
    by_pnl.sort_by(|a, b| b.1.pnl.total_cmp(&a.1.pnl));
    let best_pair = by_pnl.first().map(|(s, st)| PairExtreme {
        symbol: s.clone(),
        pnl: st.pnl,
    });
    let worst_pair = by_pnl.last().map(|(s, st)| PairExtreme {
        symbol: s.clone(),
        pnl: st.pnl,
    });
    (best_pair, worst_pair)
}
