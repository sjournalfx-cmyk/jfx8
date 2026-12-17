//! `calculateStats` port (`lib/statsUtils.ts:15`), single-pass.
//!
//! All latent TS quirks are preserved deliberately (see crate docs):
//! gross sums are sign-based over *all* completed trades, `avgWin` divides
//! that gross by the win count, expectancy reuses the all-completed win
//! rate, daily buckets drop non-ISO dates, and the drawdown peak starts
//! at 0. Float summation order matches the TS reductions (input order for
//! totals, chronological order for streaks/drawdown).

use crate::pnl::calculate_pnl_at_price;
use crate::trade::{
    completed_trades, hold_time_minutes, safe_date_key, sort_trades_chronologically,
    to_finite_number, TradeInput,
};
use std::collections::BTreeMap;

/// Per-pair accumulator (`pairStats` values in TS).
#[derive(Debug, Clone, Copy, Default)]
pub struct PairStat {
    pub pnl: f64,
    pub trades: i64,
    pub wins: i64,
}

/// `{ symbol, pnl }` for best/worst pair.
#[derive(Debug, Clone)]
pub struct PairExtreme {
    pub symbol: String,
    pub pnl: f64,
}

/// Insertion-ordered pair stats, serialized as a JSON object exactly like
/// the TS `Record<string, …>` (first-seen order, stable-sort ties).
#[derive(Debug, Default, Clone)]
pub struct PairStats(pub Vec<(String, PairStat)>);

/// Full result of `calculateStats`, field-for-field the TS return object.
#[derive(Debug, Clone)]
pub struct TradeStats {
    pub net_profit: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub avg_win: f64,
    pub avg_loss: f64,
    pub rr_ratio: f64,
    pub total_trades: i64,
    pub num_wins: i64,
    pub num_losses: i64,
    pub num_be: i64,
    pub max_consecutive_wins: i64,
    pub max_consecutive_losses: i64,
    pub largest_profit: f64,
    pub largest_loss: f64,
    pub total_commissions: f64,
    pub total_fees: f64,
    pub total_swap: f64,
    pub avg_hold_time: f64,
    pub avg_win_hold_time: f64,
    pub avg_loss_hold_time: f64,
    pub avg_be_hold_time: f64,
    pub avg_trade_pnl: f64,
    pub open_trades: i64,
    pub total_trading_days: i64,
    pub winning_days: i64,
    pub losing_days: i64,
    pub breakeven_days: i64,
    pub avg_daily_pnl: f64,
    pub avg_winning_day: f64,
    pub avg_losing_day: f64,
    pub largest_win_day: f64,
    pub largest_loss_day: f64,
    pub trade_expectancy: f64,
    pub max_drawdown: f64,
    pub avg_drawdown: f64,
    pub max_consecutive_win_days: i64,
    pub max_consecutive_loss_days: i64,
    pub pair_stats: PairStats,
    pub best_pair: Option<PairExtreme>,
    pub worst_pair: Option<PairExtreme>,
    pub avg_planned_r: f64,
    pub avg_realized_r: f64,
    pub valid_realized_r_count: i64,
}

struct HoldAcc {
    sum: f64,
    count: i64,
}
impl HoldAcc {
    fn avg(&self) -> f64 {
        if self.count > 0 {
            self.sum / self.count as f64
        } else {
            0.0
        }
    }
}

/// `calculateStats(trades)` — `trades` may be empty (all-zero result, with
/// `largest*` fields at 0, matching `Math.max(0, …)` on empty input).
pub fn calculate_stats(trades: &[TradeInput]) -> TradeStats {
    // openTrades counts Pending in the *input* (statsUtils.ts:189).
    let open_trades = trades.iter().filter(|t| t.result == "Pending").count() as i64;
    let safe = completed_trades(trades);
    let total = safe.len() as i64;

    let mut gross_profit = 0.0f64;
    let mut gross_loss_neg = 0.0f64;
    let mut net_profit = 0.0f64;
    let mut wins = 0i64;
    let mut losses = 0i64;
    let mut num_be = 0i64;
    let mut comm = 0.0f64;
    let mut fees = 0.0f64;
    let mut swap = 0.0f64;
    let mut planned_r_sum = 0.0f64;
    let mut realized_r_sum = 0.0f64;
    let mut realized_r_count = 0i64;
    let mut valid_r_count = 0i64;
    let mut largest_profit = 0.0f64;
    let mut largest_loss = 0.0f64;
    let (mut hold_all, mut hold_win, mut hold_loss, mut hold_be) = (
        HoldAcc { sum: 0.0, count: 0 },
        HoldAcc { sum: 0.0, count: 0 },
        HoldAcc { sum: 0.0, count: 0 },
        HoldAcc { sum: 0.0, count: 0 },
    );
    // Daily buckets in first-seen order (TS object insertion order drives
    // the winning/losing day sums); the map index keeps accumulation O(1).
    let mut daily_order: Vec<String> = Vec::new();
    let mut daily_map: BTreeMap<&str, usize> = BTreeMap::new();
    let mut daily_values: Vec<f64> = Vec::new();
    let mut pairs: Vec<(String, PairStat)> = Vec::new();

    for t in &safe {
        let pnl = t.pnl();
        net_profit += pnl;
        if pnl > 0.0 {
            gross_profit += pnl;
        } else if pnl < 0.0 {
            gross_loss_neg += pnl;
        }
        if pnl > largest_profit {
            largest_profit = pnl;
        }
        if pnl < largest_loss {
            largest_loss = pnl;
        }
        match t.result.as_str() {
            "Win" => wins += 1,
            "Loss" => losses += 1,
            "BE" => num_be += 1,
            _ => {}
        }
        comm += t.commissions_or_zero();
        fees += t.fees_or_zero();
        swap += t.swap_or_zero();
        planned_r_sum += to_finite_number(t.rr, 0.0);

        let sl = to_finite_number(t.stop_loss, f64::NAN);
        if sl.is_finite() && sl > 0.0 {
            valid_r_count += 1;
        }
        let risk = calculate_pnl_at_price(t, sl).abs();
        if risk.is_finite() && risk > 0.0 {
            realized_r_sum += pnl / risk;
            realized_r_count += 1;
        }

        if let Some(h) = hold_time_minutes(t) {
            hold_all.sum += h;
            hold_all.count += 1;
            match t.result.as_str() {
                "Win" => {
                    hold_win.sum += h;
                    hold_win.count += 1;
                }
                "Loss" => {
                    hold_loss.sum += h;
                    hold_loss.count += 1;
                }
                "BE" => {
                    hold_be.sum += h;
                    hold_be.count += 1;
                }
                _ => {}
            }
        }

        if let Some(key) = safe_date_key(&t.date) {
            match daily_map.get(key) {
                Some(&idx) => daily_values[idx] += pnl,
                None => {
                    daily_map.insert(key, daily_values.len());
                    daily_order.push(key.to_string());
                    daily_values.push(pnl);
                }
            }
        }

        let pair_name = if t.pair.is_empty() {
            "UNKNOWN".to_string()
        } else {
            t.pair.to_uppercase()
        };
        match pairs.iter_mut().find(|(name, _)| *name == pair_name) {
            Some((_, st)) => {
                st.pnl += pnl;
                st.trades += 1;
                if t.result == "Win" {
                    st.wins += 1;
                }
            }
            None => pairs.push((
                pair_name,
                PairStat {
                    pnl,
                    trades: 1,
                    wins: i64::from(t.result == "Win"),
                },
            )),
        }
    }

    let gross_loss = gross_loss_neg.abs();
    let win_rate = if total > 0 {
        wins as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    let profit_factor = if gross_loss > 0.0 {
        gross_profit / gross_loss
    } else if gross_profit > 0.0 {
        f64::INFINITY
    } else {
        0.0
    };
    let avg_win = if wins > 0 {
        gross_profit / wins as f64
    } else {
        0.0
    };
    let avg_loss = if losses > 0 {
        gross_loss / losses as f64
    } else {
        0.0
    };
    let rr_ratio = if avg_loss > 0.0 {
        avg_win / avg_loss
    } else {
        0.0
    };

    // Chronological pass: streaks + drawdown (peak/equity start at 0).
    let sorted = sort_trades_chronologically(&safe);
    let (mut max_wins, mut max_losses) = (0i64, 0i64);
    let (mut cur_wins, mut cur_losses) = (0i64, 0i64);
    let (mut peak, mut equity, mut max_dd, mut total_dd, mut dd_count) =
        (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0i64);
    for t in &sorted {
        match t.result.as_str() {
            "Win" => {
                cur_wins += 1;
                cur_losses = 0;
                if cur_wins > max_wins {
                    max_wins = cur_wins;
                }
            }
            "Loss" => {
                cur_losses += 1;
                cur_wins = 0;
                if cur_losses > max_losses {
                    max_losses = cur_losses;
                }
            }
            _ => {
                cur_wins = 0;
                cur_losses = 0;
            }
        }
        equity += t.pnl();
        if equity > peak {
            peak = equity;
        }
        let dd = peak - equity;
        if dd > 0.0 {
            if dd > max_dd {
                max_dd = dd;
            }
            total_dd += dd;
            dd_count += 1;
        }
    }

    let daily =
        crate::stats_agg::daily_aggregates(&daily_values, &daily_map, &daily_order, net_profit);
    let (
        winning_days,
        losing_days,
        breakeven_days,
        avg_daily_pnl,
        avg_winning_day,
        avg_losing_day,
        largest_win_day,
        largest_loss_day,
        max_consecutive_win_days,
        max_consecutive_loss_days,
        total_trading_days,
    ) = daily;

    let (best_pair, worst_pair) = crate::stats_agg::pair_extremes(&pairs);

    let expectancy = if total > 0 {
        (win_rate / 100.0) * avg_win - (1.0 - win_rate / 100.0) * avg_loss
    } else {
        0.0
    };

    TradeStats {
        net_profit,
        gross_profit,
        gross_loss,
        win_rate,
        profit_factor,
        avg_win,
        avg_loss,
        rr_ratio,
        total_trades: total,
        num_wins: wins,
        num_losses: losses,
        num_be,
        max_consecutive_wins: max_wins,
        max_consecutive_losses: max_losses,
        largest_profit,
        largest_loss,
        total_commissions: comm,
        total_fees: fees,
        total_swap: swap,
        avg_hold_time: hold_all.avg(),
        avg_win_hold_time: hold_win.avg(),
        avg_loss_hold_time: hold_loss.avg(),
        avg_be_hold_time: hold_be.avg(),
        avg_trade_pnl: if total > 0 {
            net_profit / total as f64
        } else {
            0.0
        },
        open_trades,
        total_trading_days,
        winning_days,
        losing_days,
        breakeven_days,
        avg_daily_pnl,
        avg_winning_day,
        avg_losing_day,
        largest_win_day,
        largest_loss_day,
        trade_expectancy: expectancy,
        max_drawdown: max_dd,
        avg_drawdown: if dd_count > 0 {
            total_dd / dd_count as f64
        } else {
            0.0
        },
        max_consecutive_win_days,
        max_consecutive_loss_days,
        pair_stats: PairStats(pairs),
        best_pair,
        worst_pair,
        avg_planned_r: if total > 0 {
            planned_r_sum / total as f64
        } else {
            0.0
        },
        avg_realized_r: if realized_r_count > 0 {
            realized_r_sum / realized_r_count as f64
        } else {
            0.0
        },
        valid_realized_r_count: valid_r_count,
    }
}
