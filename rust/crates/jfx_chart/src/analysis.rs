//! Explained analysis: every drawn object carries a data-backed `reason`
//! citing the actual bars (UTC time + price) it rests on.
//!
//! Two methods are implemented in full — `price_action` (fractal swings,
//! HH/HL-LH/LL trend, trendline through at least 2 trend swings, S/R
//! levels with at least 2 reactions, candle-pattern trigger, with-trend
//! trades only) and
//! `smc` (BOS/CHoCH structure breaks, the last opposite-colour order block
//! before the impulsive leg, FVG imbalance, liquidity, premium/discount).
//! The default `smc_lite` keeps the previous hark behaviour: it explains
//! the objects the legacy renderer already drew (trendline, BOS, auto
//! zone) and never proposes a trade. Analysis only — nothing here places
//! or sizes orders.

use serde::{Deserialize, Serialize};

use crate::{detect_swings, fmt_price, pip_size, Bar, ChartSpec, Detected, Swing};

/// Analysis method selected on the spec (`"method"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisMethod {
    /// Legacy hark behaviour (default): explain the smc-lite overlays the
    /// renderer already draws; no trade plan is produced.
    #[default]
    SmcLite,
    /// Classical price action rules (see module docs).
    PriceAction,
    /// Full smart-money rules (BOS/CHoCH, order blocks, FVG, liquidity,
    /// premium/discount).
    Smc,
}

impl AnalysisMethod {
    /// Parse `"price_action" | "smc" | "smc_lite"` (case-insensitive,
    /// `smc-lite` / `price-action` aliases accepted).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "price_action" | "price-action" | "priceaction" => Ok(Self::PriceAction),
            "smc" => Ok(Self::Smc),
            "smc_lite" | "smc-lite" | "smclite" => Ok(Self::SmcLite),
            other => Err(format!(
                "method must be \"price_action\"|\"smc\"|\"smc_lite\", got '{other}'"
            )),
        }
    }

    /// Wire value (`"price_action"` / `"smc"` / `"smc_lite"`).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SmcLite => "smc_lite",
            Self::PriceAction => "price_action",
            Self::Smc => "smc",
        }
    }

    /// True for the two full methods (explained shapes/trade rendered;
    /// numbered badges + legend only with `"legend": true`).
    #[must_use]
    pub fn is_explained(&self) -> bool {
        matches!(self, Self::PriceAction | Self::Smc)
    }
}

/// One numbered object the engine drew (trendline, swing, zone, BOS, …).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnalysedObject {
    /// 1-based number shown on the chart badge and in the legend.
    pub id: usize,
    /// Object kind: `trendline`, `swing_high`, `swing_low`, `resistance`,
    /// `support`, `trigger`, `bos`, `choch`, `order_block`, `fvg`,
    /// `liquidity`, `premium_discount`, `trade`, `supply_zone`,
    /// `demand_zone`.
    pub kind: String,
    /// Price(s) defining the object (level, zone edges, line points).
    pub prices: Vec<f64>,
    /// Bar time(s) (unix seconds) the object rests on.
    pub bar_times: Vec<i64>,
    /// Full data-backed reason citing the bars by UTC time and price.
    pub reason: String,
    /// Compact reason for the chart legend (<= 90 chars).
    pub short_reason: String,
}

/// A justified trade plan (never an order — analysis only).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExplainedTrade {
    /// `buy` or `sell`.
    pub side: String,
    /// Entry price.
    pub entry: f64,
    /// Stop-loss price.
    pub stop_loss: f64,
    /// Take-profit price.
    pub take_profit: f64,
    /// Reward:risk ratio (`|tp-entry| / |entry-sl|`).
    pub rr: f64,
    /// Why this entry (trigger / order-block bar, cited).
    pub entry_reason: String,
    /// Why this stop (invalidating swing / OB edge, cited).
    pub sl_reason: String,
    /// Why this target (next level / opposite swing, cited).
    pub tp_reason: String,
}

/// The full explained analysis returned with a chart.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Analysis {
    /// Method used (`price_action` / `smc` / `smc_lite`).
    pub method: AnalysisMethod,
    /// `buy`, `sell` or `none`.
    pub bias: String,
    /// Why the bias follows, citing the proving swings/bars.
    pub bias_reason: String,
    /// Every drawn object, numbered in draw order.
    pub objects: Vec<AnalysedObject>,
    /// Trade plan, or `null` when no setup passes every rule.
    pub trade: Option<ExplainedTrade>,
    /// Why `trade` is null (absent when a trade is proposed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_trade_reason: Option<String>,
    /// What invalidates the bias (cites the invalidating bar/level).
    pub invalidation: String,
}

/// Format a bar time as `12 Dec 09:00` (UTC) for reasons/legends.
#[must_use]
pub fn format_bar_time(time: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(time, 0)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
        .format("%d %b %H:%M")
        .to_string()
}

fn p(symbol: &str, price: f64) -> String {
    fmt_price(symbol, price)
}

/// `1.29273 (13 Dec 22:00)` — a cited bar.
fn cite(symbol: &str, price: f64, time: i64) -> String {
    format!("{} ({})", p(symbol, price), format_bar_time(time))
}

fn shorten(reason: &str) -> String {
    if reason.chars().count() <= 80 {
        return reason.to_string();
    }
    let mut cut: String = reason.chars().take(77).collect();
    if let Some(pos) = cut.rfind(' ') {
        cut.truncate(pos);
    }
    format!("{cut}...")
}

fn obj(
    id: usize,
    kind: &str,
    prices: Vec<f64>,
    bar_times: Vec<i64>,
    reason: String,
) -> AnalysedObject {
    let short_reason = shorten(&reason);
    // Round to 1e-6 so scaled-fixture float artifacts (e.g. 161.33100000000002)
    // never leak into JSON.
    let prices: Vec<f64> = prices.iter().map(|p| (p * 1e6).round() / 1e6).collect();
    AnalysedObject {
        id,
        kind: kind.to_string(),
        prices,
        bar_times,
        reason,
        short_reason,
    }
}

/// `price (time), price (time), price (time)` for an FVG's three bars
/// (gap-edge extremes + middle close), each cited with its bar time.
fn fvg_cites(symbol: &str, bars: &[Bar], f: &Fvg) -> String {
    let bullish = f.direction == "bullish";
    let first = &bars[f.first_idx];
    let mid = &bars[f.middle_idx];
    let last = &bars[f.last_idx];
    format!(
        "{}, {}, {}",
        cite(
            symbol,
            if bullish { first.high } else { first.low },
            first.time
        ),
        cite(symbol, mid.close, mid.time),
        cite(
            symbol,
            if bullish { last.low } else { last.high },
            last.time
        )
    )
}

fn idx_of(bars: &[Bar], time: i64) -> Option<usize> {
    bars.iter().position(|b| b.time == time)
}

fn avg_range(bars: &[Bar], tail: usize) -> f64 {
    let start = bars.len().saturating_sub(tail.max(1));
    let slice = &bars[start..];
    if slice.is_empty() {
        return 0.0;
    }
    slice.iter().map(|b| (b.high - b.low).abs()).sum::<f64>() / slice.len() as f64
}

fn total_range(bars: &[Bar]) -> f64 {
    let hi = bars.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max);
    let lo = bars.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
    if hi.is_finite() && lo.is_finite() {
        hi - lo
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------
// Shared swing tails
// ---------------------------------------------------------------------------

/// Monotonic tail of `seq` walking backwards: each older swing must be
/// strictly on the far side of the last kept one (`older_higher` for a
/// decreasing-in-time sequence). Returns swings in time order.
fn monotonic_tail(seq: &[&Swing], older_higher: bool, max: usize) -> Vec<Swing> {
    let mut tail: Vec<Swing> = Vec::new();
    let mut prev: Option<f64> = None;
    for s in seq.iter().rev() {
        if let Some(prev_price) = prev {
            let ok = if older_higher {
                s.price > prev_price
            } else {
                s.price < prev_price
            };
            if !ok {
                break;
            }
        }
        prev = Some(s.price);
        tail.push((*s).clone());
        if tail.len() == max {
            break;
        }
    }
    tail.reverse();
    tail
}

fn lows_phrase(seq: &[Swing]) -> &'static str {
    if seq.len() >= 2 && seq.windows(2).all(|w| w[1].price < w[0].price) {
        "lower lows"
    } else {
        "lows"
    }
}

fn highs_phrase(seq: &[Swing]) -> &'static str {
    if seq.len() >= 2 && seq.windows(2).all(|w| w[1].price > w[0].price) {
        "higher highs"
    } else {
        "highs"
    }
}

// ---------------------------------------------------------------------------
// FVG (fair value gaps)
// ---------------------------------------------------------------------------

/// A 3-candle fair-value gap.
#[derive(Debug, Clone, PartialEq)]
pub struct Fvg {
    /// `bullish` (gap up) or `bearish` (gap down).
    pub direction: String,
    /// Index of the first gap candle.
    pub first_idx: usize,
    /// Index of the middle gap candle.
    pub middle_idx: usize,
    /// Index of the last gap candle.
    pub last_idx: usize,
    /// Lower zone edge.
    pub lo: f64,
    /// Upper zone edge.
    pub hi: f64,
    /// True when a later bar traded through the far edge.
    pub filled: bool,
}

/// All 3-candle FVGs in `bars` (bullish: `low[i+1] > high[i-1]`; bearish:
/// `high[i+1] < low[i-1]`), with fills judged against later bars.
#[must_use]
pub fn find_fvgs(bars: &[Bar]) -> Vec<Fvg> {
    let mut out = Vec::new();
    if bars.len() < 3 {
        return out;
    }
    for i in 1..bars.len() - 1 {
        if bars[i + 1].low > bars[i - 1].high {
            let (lo, hi) = (bars[i - 1].high, bars[i + 1].low);
            let filled = bars[i + 2..].iter().any(|b| b.low <= lo);
            out.push(Fvg {
                direction: "bullish".to_string(),
                first_idx: i - 1,
                middle_idx: i,
                last_idx: i + 1,
                lo,
                hi,
                filled,
            });
        }
        if bars[i + 1].high < bars[i - 1].low {
            let (lo, hi) = (bars[i + 1].high, bars[i - 1].low);
            let filled = bars[i + 2..].iter().any(|b| b.high >= hi);
            out.push(Fvg {
                direction: "bearish".to_string(),
                first_idx: i - 1,
                middle_idx: i,
                last_idx: i + 1,
                lo,
                hi,
                filled,
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Order-block picker (SMC)
// ---------------------------------------------------------------------------

/// The order block picked for an impulsive leg, plus why nearer candidates
/// were rejected (each rejection cites its bar).
#[derive(Debug, Clone, PartialEq)]
pub struct OrderBlockPick {
    /// Index of the OB candle in the analysed slice.
    pub bar_index: usize,
    /// OB candle time (unix seconds).
    pub time: i64,
    /// Lower zone edge (body-to-wick zone).
    pub from_price: f64,
    /// Upper zone edge.
    pub to_price: f64,
    /// The FVG inside the leg that validates this block, if any was found
    /// at pick time (always present on a successful pick).
    pub fvg: Option<Fvg>,
    /// Rejections for nearer opposite-colour candidates, newest first.
    pub rejected: Vec<String>,
}

/// Pick the order block for the impulsive leg ending at `break_idx`:
/// the **last opposite-colour candle** at/after `leg_start_idx` and before
/// the break (bearish OB = last up-candle before a down impulse; bullish
/// OB mirrored), scanning newest-first. A candidate is valid only when
/// (a) the leg left a matching FVG after it and before the break, and
/// (b) it is unmitigated — no bar after the break closed through the
/// zone's far edge. Rejected candidates are recorded with their bar.
#[must_use]
pub fn pick_order_block(
    symbol: &str,
    bars: &[Bar],
    break_idx: usize,
    leg_start_idx: usize,
    bullish: bool,
) -> Option<OrderBlockPick> {
    if break_idx == 0 || break_idx >= bars.len() || leg_start_idx >= break_idx {
        return None;
    }
    let fvgs = find_fvgs(bars);
    let want_dir = if bullish { "bullish" } else { "bearish" };
    let mut rejected: Vec<String> = Vec::new();
    let mut j = break_idx - 1;
    loop {
        let b = &bars[j];
        let opposite = if bullish {
            b.close < b.open
        } else {
            b.close > b.open
        };
        if opposite {
            // Zone: body edge -> wick extreme (supply: body-top..high,
            // demand: low..body-bottom), matching the hark auto zone.
            let (lo, hi) = if bullish {
                (b.low, b.open.min(b.close))
            } else {
                (b.open.max(b.close), b.high)
            };
            let tstr = format_bar_time(b.time);
            if hi - lo <= 0.0 {
                rejected.push(format!(
                    "candidate {tstr} rejected: zero-height zone"
                ));
            } else {
                // Mitigated: a post-break bar closed through the far edge.
                let mit = (break_idx + 1..bars.len()).find(|&k| {
                    if bullish {
                        bars[k].close < lo
                    } else {
                        bars[k].close > hi
                    }
                });
                if let Some(k) = mit {
                    rejected.push(format!(
                        "candidate {tstr} rejected: mitigated, bar {} closed beyond the zone at {}",
                        format_bar_time(bars[k].time),
                        if bullish {
                            crate::fmt_price(symbol, lo)
                        } else {
                            crate::fmt_price(symbol, hi)
                        }
                    ));
                } else {
                    // FVG inside the leg, at/after the candidate, starting
                    // no later than the break bar.
                    let fvg = fvgs.iter().find(|f| {
                        f.direction == want_dir
                            && f.first_idx >= j
                            && f.first_idx <= break_idx
                    });
                    match fvg {
                        Some(f) => {
                            return Some(OrderBlockPick {
                                bar_index: j,
                                time: b.time,
                                from_price: lo,
                                to_price: hi,
                                fvg: Some(f.clone()),
                                rejected,
                            });
                        }
                        None => {
                            rejected.push(format!(
                                "candidate {tstr} rejected: no {want_dir} FVG in the leg after it"
                            ));
                        }
                    }
                }
            }
        }
        if j == leg_start_idx {
            break;
        }
        j -= 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Structure events (BOS / CHoCH)
// ---------------------------------------------------------------------------

/// One break of structure: a close through the last confirmed swing.
#[derive(Debug, Clone, PartialEq)]
pub struct StructureEvent {
    /// `bos` (continuation) or `choch` (first break against the prior trend).
    pub kind: String,
    /// `up` or `down`.
    pub direction: String,
    /// Bar index of the closing break bar.
    pub break_idx: usize,
    /// Break bar time.
    pub break_time: i64,
    /// Break bar close price.
    pub break_close: f64,
    /// Broken swing time.
    pub swing_time: i64,
    /// Broken swing price.
    pub swing_price: f64,
    /// Prior trend direction before this event (`None` for the first).
    pub prior_direction: Option<String>,
}

/// Walk the bars confirming fractal swings with a `lookback` lag (the same
/// lagged-confirmation rule as `detect_bos`) and classify every close
/// through the last confirmed swing: continuation of the prior break
/// direction is a BOS, the first break against it is a CHoCH. The first
/// break ever is labelled BOS (it establishes the trend).
#[must_use]
pub fn classify_breaks(bars: &[Bar], lookback: usize) -> Vec<StructureEvent> {
    let lookback = lookback.clamp(1, 10);
    let mut last_high: Option<(i64, f64)> = None;
    let mut last_low: Option<(i64, f64)> = None;
    let mut events: Vec<StructureEvent> = Vec::new();
    let mut prior: Option<String> = None;
    for i in 0..bars.len() {
        if i >= lookback {
            let s = i - lookback;
            let lo = s.saturating_sub(lookback);
            let hi = (s + lookback).min(bars.len().saturating_sub(1));
            if (lo..=hi).all(|j| j == s || bars[j].high < bars[s].high) {
                last_high = Some((bars[s].time, bars[s].high));
            }
            if (lo..=hi).all(|j| j == s || bars[j].low > bars[s].low) {
                last_low = Some((bars[s].time, bars[s].low));
            }
        }
        let prev_close = if i == 0 { bars[i].close } else { bars[i - 1].close };
        let push = |dir: &str, swing_time: i64, swing_price: f64,
                        events: &mut Vec<StructureEvent>,
                        prior: &mut Option<String>| {
            let kind = match prior.as_deref() {
                None => "bos",
                Some(d) if d == dir => "bos",
                Some(_) => "choch",
            };
            events.push(StructureEvent {
                kind: kind.to_string(),
                direction: dir.to_string(),
                break_idx: i,
                break_time: bars[i].time,
                break_close: bars[i].close,
                swing_time,
                swing_price,
                prior_direction: prior.clone(),
            });
            *prior = Some(dir.to_string());
        };
        if let Some((t, price)) = last_low {
            if bars[i].close < price && prev_close >= price {
                push("down", t, price, &mut events, &mut prior);
            }
        }
        if let Some((t, price)) = last_high {
            if bars[i].close > price && prev_close <= price {
                push("up", t, price, &mut events, &mut prior);
            }
        }
    }
    events
}

// ---------------------------------------------------------------------------
// Price action
// ---------------------------------------------------------------------------

struct Level {
    price: f64,
    reactions: Vec<Swing>,
}

/// Cluster swing extremes (by `kind`) whose prices lie within `tol` of the
/// cluster's first price; keep clusters with >= 2 reactions.
fn cluster_levels(swings: &[Swing], kind: &str, tol: f64) -> Vec<Level> {
    let mut pts: Vec<&Swing> = swings.iter().filter(|s| s.kind == kind).collect();
    pts.sort_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal));
    let mut levels: Vec<Level> = Vec::new();
    for s in pts {
        if let Some(last) = levels.last_mut() {
            // Extend the open cluster while within tol of its first price.
            let first = last.reactions.first().map(|r| r.price).unwrap_or(f64::NAN);
            if s.price - first <= tol {
                last.reactions.push(s.clone());
                continue;
            }
        }
        levels.push(Level {
            price: s.price,
            reactions: vec![s.clone()],
        });
    }
    for lv in &mut levels {
        let mut prices: Vec<f64> = lv.reactions.iter().map(|r| r.price).collect();
        prices.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        lv.price = prices[prices.len() / 2];
        lv.reactions.sort_by_key(|s| s.time);
    }
    levels.retain(|l| l.reactions.len() >= 2);
    levels
}

fn level_reason(symbol: &str, name: &str, lv: &Level) -> String {
    let list = lv
        .reactions
        .iter()
        .map(|s| cite(symbol, s.price, s.time))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{name} {} from {} reactions: {list}",
        p(symbol, lv.price),
        lv.reactions.len()
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Pat {
    PinSell,
    PinBuy,
    EngulfSell,
    EngulfBuy,
    InsideSell,
    InsideBuy,
}

impl Pat {
    fn name(&self) -> &'static str {
        match self {
            Self::PinSell => "bearish pin bar",
            Self::PinBuy => "bullish pin bar",
            Self::EngulfSell => "bearish engulfing",
            Self::EngulfBuy => "bullish engulfing",
            Self::InsideSell => "inside-bar break (bearish)",
            Self::InsideBuy => "inside-bar break (bullish)",
        }
    }
    fn is_sell(&self) -> bool {
        matches!(self, Self::PinSell | Self::EngulfSell | Self::InsideSell)
    }
}

fn pin_up(b: &Bar) -> bool {
    let body = (b.close - b.open).abs();
    let range = b.high - b.low;
    let upper = b.high - b.open.max(b.close);
    range > 0.0 && upper >= 2.0 * body.max(1e-12) && upper >= 0.5 * range && b.close <= b.open
}
fn pin_dn(b: &Bar) -> bool {
    let body = (b.close - b.open).abs();
    let range = b.high - b.low;
    let lower = b.open.min(b.close) - b.low;
    range > 0.0 && lower >= 2.0 * body.max(1e-12) && lower >= 0.5 * range && b.close >= b.open
}
fn engulf_sell(b: &Bar, prev: &Bar) -> bool {
    b.close < prev.open.min(prev.close) && b.open > prev.open.max(prev.close)
}
fn engulf_buy(b: &Bar, prev: &Bar) -> bool {
    b.close > prev.open.max(prev.close) && b.open < prev.open.min(prev.close)
}

/// Most recent candle pattern at a level/trendline in the trend direction,
/// scanning the last `window` bars newest-first. Returns
/// `(trigger_idx, pattern, level_price, level_kind_name, inside_idx)`.
#[allow(clippy::too_many_arguments)]
fn find_trigger(
    bars: &[Bar],
    sell: bool,
    resistance: Option<f64>,
    support: Option<f64>,
    line: Option<(&Swing, &Swing)>,
    tol: f64,
    window: usize,
) -> Option<(usize, Pat, f64, String, Option<usize>)> {
    let line_at = |time: i64| -> Option<f64> {
        let (a, b) = line?;
        if b.time == a.time {
            return None;
        }
        let f = (time - a.time) as f64 / (b.time - a.time) as f64;
        Some(a.price + f * (b.price - a.price))
    };
    let at_level = |bar: &Bar, t: i64| -> Option<(f64, String)> {
        if sell {
            if let Some(r) = resistance {
                if (bar.high - r).abs() <= tol {
                    return Some((r, "resistance".to_string()));
                }
            }
            if let Some(v) = line_at(t) {
                if (bar.high - v).abs() <= tol {
                    return Some((v, "trendline".to_string()));
                }
            }
        } else {
            if let Some(s) = support {
                if (bar.low - s).abs() <= tol {
                    return Some((s, "support".to_string()));
                }
            }
            if let Some(v) = line_at(t) {
                if (bar.low - v).abs() <= tol {
                    return Some((v, "trendline".to_string()));
                }
            }
        }
        None
    };
    let start = bars.len().saturating_sub(window.max(1));
    let mut i = bars.len();
    while i > start {
        i -= 1;
        let b = &bars[i];
        // Inside-bar break: bar i-1 inside i-2, bar i closes through it.
        if i >= 2 {
            let (ib, prev_ib) = (&bars[i - 1], &bars[i - 2]);
            let inside = ib.high <= prev_ib.high && ib.low >= prev_ib.low;
            if inside {
                let broke_sell = b.close < ib.low;
                let broke_buy = b.close > ib.high;
                if (sell && broke_sell) || (!sell && broke_buy) {
                    if let Some((lv, kind)) = at_level(ib, ib.time) {
                        return Some((
                            i,
                            if sell { Pat::InsideSell } else { Pat::InsideBuy },
                            lv,
                            kind,
                            Some(i - 1),
                        ));
                    }
                }
            }
        }
        let pat = if sell {
            if pin_up(b) {
                Some(Pat::PinSell)
            } else if i >= 1 && engulf_sell(b, &bars[i - 1]) {
                Some(Pat::EngulfSell)
            } else {
                None
            }
        } else if pin_dn(b) {
            Some(Pat::PinBuy)
        } else if i >= 1 && engulf_buy(b, &bars[i - 1]) {
            Some(Pat::EngulfBuy)
        } else {
            None
        };
        if let Some(pat) = pat {
            if let Some((lv, kind)) = at_level(b, b.time) {
                return Some((i, pat, lv, kind, None));
            }
        }
    }
    None
}

fn analyse_price_action(symbol: &str, bars: &[Bar], lookback: usize) -> Analysis {
    let pip = pip_size(symbol, bars.last().map(|b| b.close).unwrap_or(1.0));
    let swings = detect_swings(bars, lookback);
    let highs: Vec<&Swing> = swings.iter().filter(|s| s.kind == "high").collect();
    let lows: Vec<&Swing> = swings.iter().filter(|s| s.kind == "low").collect();
    let dec_highs = monotonic_tail(&highs, true, 4); // LH tail (time-decreasing)
    let inc_highs = monotonic_tail(&highs, false, 4); // HH tail (time-increasing)
    let inc_lows = monotonic_tail(&lows, false, 4); // HL tail (time-increasing)
    let dec_lows = monotonic_tail(&lows, true, 4); // LL tail (time-decreasing)

    // Trend: proven HH/HL or LH/LL, or resumed when the monotonic tail on
    // one side is broken through the opposite side's last extreme.
    let up_proven = inc_highs.len() >= 2 && inc_lows.len() >= 2;
    let down_proven = dec_highs.len() >= 2 && dec_lows.len() >= 2;
    let last = bars.last().expect("non-empty");
    // First bar after `swing` closing beyond its price in `down` direction.
    let broke_below = |swing: &Swing| -> Option<usize> {
        let from = idx_of(bars, swing.time).map(|i| i + 1).unwrap_or(0);
        (from..bars.len()).find(|&i| bars[i].close < swing.price)
    };
    let broke_above = |swing: &Swing| -> Option<usize> {
        let from = idx_of(bars, swing.time).map(|i| i + 1).unwrap_or(0);
        (from..bars.len()).find(|&i| bars[i].close > swing.price)
    };
    let down_resumed = if dec_highs.len() >= 3 && inc_lows.len() >= 2 {
        inc_lows.last().and_then(broke_below)
    } else {
        None
    };
    let up_resumed = if inc_lows.len() >= 3 && dec_highs.len() >= 2 {
        dec_highs.last().and_then(broke_above)
    } else {
        None
    };

    #[derive(Clone, Copy, PartialEq)]
    enum Trend {
        Up,
        Down,
        Range,
    }
    let trend = if up_proven && !down_proven {
        Trend::Up
    } else if down_proven && !up_proven {
        Trend::Down
    } else if up_proven && down_proven {
        // Both proven (rare): the side whose tail ends later wins.
        let uh = inc_highs.last().map(|s| s.time).unwrap_or(i64::MIN);
        let dh = dec_highs.last().map(|s| s.time).unwrap_or(i64::MIN);
        if uh >= dh { Trend::Up } else { Trend::Down }
    } else if down_resumed.is_some() {
        Trend::Down
    } else if up_resumed.is_some() {
        Trend::Up
    } else {
        Trend::Range
    };

    let swing_list = |v: &[Swing]| -> String {
        v.iter()
            .map(|s| format!("{} {}", s.label, cite(symbol, s.price, s.time)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (bias, bias_reason) = match trend {
        Trend::Up if up_proven => (
            "buy",
            format!(
                "Buy bias: HH/HL uptrend - swing highs {} and swing lows {}",
                swing_list(&inc_highs[inc_highs.len().saturating_sub(2)..]),
                swing_list(&inc_lows[inc_lows.len().saturating_sub(2)..])
            ),
        ),
        Trend::Down if down_proven => (
            "sell",
            format!(
                "Sell bias: LH/LL downtrend - swing highs {} and swing lows {}",
                swing_list(&dec_highs[dec_highs.len().saturating_sub(2)..]),
                swing_list(&dec_lows[dec_lows.len().saturating_sub(2)..])
            ),
        ),
        Trend::Down => {
            let hl = inc_lows.last().expect("HL tail");
            let bi = down_resumed.expect("break idx");
            let bb = &bars[bi];
            (
                "sell",
                format!(
                    "Sell bias: lower-highs tail {} with {} {}, then the last HL {} was broken by the close {}",
                    swing_list(&dec_highs[dec_highs.len().saturating_sub(3)..]),
                    lows_phrase(&inc_lows),
                    swing_list(&inc_lows),
                    cite(symbol, hl.price, hl.time),
                    cite(symbol, bb.close, bb.time)
                ),
            )
        }
        Trend::Up => {
            let lh = dec_highs.last().expect("LH tail");
            let bi = up_resumed.expect("break idx");
            let bb = &bars[bi];
            (
                "buy",
                format!(
                    "Buy bias: higher-lows tail {} with {} {}, then the last LH {} was broken by the close {}",
                    swing_list(&inc_lows[inc_lows.len().saturating_sub(3)..]),
                    highs_phrase(&dec_highs),
                    swing_list(&dec_highs),
                    cite(symbol, lh.price, lh.time),
                    cite(symbol, bb.close, bb.time)
                ),
            )
        }
        Trend::Range => {
            let mut parts: Vec<String> = Vec::new();
            if dec_highs.len() >= 2 {
                parts.push(format!("lower highs {}", swing_list(&dec_highs)));
            }
            if inc_lows.len() >= 2 {
                parts.push(format!("higher lows {}", swing_list(&inc_lows)));
            }
            if inc_highs.len() >= 2 {
                parts.push(format!("higher highs {}", swing_list(&inc_highs)));
            }
            if dec_lows.len() >= 2 {
                parts.push(format!("lower lows {}", swing_list(&dec_lows)));
            }
            let detail = if parts.is_empty() {
                "no two-swing monotonic tail on either side".to_string()
            } else {
                parts.join(" but ")
            };
            (
                "none",
                format!(
                    "No bias (range): {detail}; HH/HL and LH/LL are not both proven, so there is no with-trend direction"
                ),
            )
        }
    };

    let sell = bias == "sell";
    let buy = bias == "buy";
    let mut objects: Vec<AnalysedObject> = Vec::new();
    let mut next_id = 1usize;
    let push_obj = |objects: &mut Vec<AnalysedObject>,
                        next_id: &mut usize,
                        kind: &str,
                        prices: Vec<f64>,
                        times: Vec<i64>,
                        reason: String| {
        objects.push(obj(*next_id, kind, prices, times, reason));
        *next_id += 1;
    };

    // S/R clusters first (needed for trigger/trade), drawn after trendline.
    let range = total_range(bars);
    let level_tol = (3.0 * pip).max(range * 0.03);
    let res_levels = cluster_levels(&swings, "high", level_tol);
    let sup_levels = cluster_levels(&swings, "low", level_tol);
    // Nearest resistance above last close; nearest support below the
    // resistance (or last close) — the next downside/upside reaction level.
    let resistance = res_levels
        .iter()
        .filter(|l| l.price > last.close)
        .min_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal));
    let support_ref = resistance.map_or(last.close, |r| r.price);
    let support = sup_levels
        .iter()
        .filter(|l| l.price < support_ref && !(buy && l.price >= last.close))
        .max_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal))
        .or_else(|| {
            if buy {
                sup_levels
                    .iter()
                    .filter(|l| l.price < last.close)
                    .max_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal))
            } else {
                None
            }
        });

    // Trendline through the last two trend-side swings (>= 2 required).
    let trend_tail: Vec<Swing> = match trend {
        Trend::Down => dec_highs.clone(),
        Trend::Up => inc_lows.clone(),
        Trend::Range => Vec::new(),
    };
    let mut line_pair: Option<(Swing, Swing)> = None;
    let line_tol = (3.0 * pip).max(avg_range(bars, 20) * 0.25);
    if trend_tail.len() >= 2 {
        let a = trend_tail[trend_tail.len() - 2].clone();
        let bnew = trend_tail[trend_tail.len() - 1].clone();
        let line_at = |t: i64| -> f64 {
            if bnew.time == a.time {
                return a.price;
            }
            a.price + (t - a.time) as f64 / (bnew.time - a.time) as f64 * (bnew.price - a.price)
        };
        // Third touch: any other trend-side swing on the line.
        let third = trend_tail
            .iter()
            .filter(|s| s.time != a.time && s.time != bnew.time)
            .find(|s| (s.price - line_at(s.time)).abs() <= line_tol);
        // Violations after the second point.
        let mut viol_count = 0usize;
        let mut first_viol: Option<String> = None;
        if let Some(bi) = idx_of(bars, bnew.time) {
            for bar in &bars[bi + 1..] {
                let lv = line_at(bar.time);
                let bad = if sell { bar.high > lv + line_tol } else { bar.low < lv - line_tol };
                if bad {
                    viol_count += 1;
                    if first_viol.is_none() {
                        first_viol = Some(cite(symbol, if sell { bar.high } else { bar.low }, bar.time));
                    }
                }
            }
        }
        let side_word = if sell { "swing highs" } else { "swing lows" };
        let third_txt = match third {
            Some(s) => format!(
                "third touch {} lies on the line and was rejected",
                cite(symbol, s.price, s.time)
            ),
            None => "unconfirmed: only these two swing touches, no third touch on the line".to_string(),
        };
        let viol_txt = if viol_count == 0 {
            "no violations after the second point".to_string()
        } else {
            format!(
                "{viol_count} violation(s) after the second point, first {}",
                first_viol.unwrap_or_default()
            )
        };
        push_obj(
            &mut objects,
            &mut next_id,
            "trendline",
            vec![a.price, bnew.price],
            vec![a.time, bnew.time],
            format!(
                "Trendline joins {side_word} {} and {}; {third_txt}; {viol_txt}",
                cite(symbol, a.price, a.time),
                cite(symbol, bnew.price, bnew.time)
            ),
        );
        line_pair = Some((a, bnew));
    }

    if let Some(lv) = resistance {
        let mut reason = level_reason(symbol, "Resistance", lv);
        if lv.price < last.close {
            reason.push_str(&format!(
                " - already broken by the last close {}",
                cite(symbol, last.close, last.time)
            ));
        }
        push_obj(
            &mut objects,
            &mut next_id,
            "resistance",
            vec![lv.price],
            lv.reactions.iter().map(|s| s.time).collect(),
            reason,
        );
    }
    if let Some(lv) = support {
        let mut reason = level_reason(symbol, "Support", lv);
        if lv.price > last.close {
            reason.push_str(&format!(
                " - already broken by the last close {} (now overhead resistance)",
                cite(symbol, last.close, last.time)
            ));
        }
        push_obj(
            &mut objects,
            &mut next_id,
            "support",
            vec![lv.price],
            lv.reactions.iter().map(|s| s.time).collect(),
            reason,
        );
    }

    // Swing labels for the trendline points + the broken swing (resumed).
    if let Some((a, bnew)) = &line_pair {
        for s in [a, bnew] {
            let kind_name = if s.kind == "high" { "swing high" } else { "swing low" };
            push_obj(
                &mut objects,
                &mut next_id,
                if s.kind == "high" { "swing_high" } else { "swing_low" },
                vec![s.price],
                vec![s.time],
                format!(
                    "{} {} fractal {} (lookback {lookback}) proving the trend side",
                    s.label,
                    cite(symbol, s.price, s.time),
                    kind_name
                ),
            );
        }
    }
    if trend == Trend::Down {
        if let Some(hl) = inc_lows.last() {
            if let Some(bi) = down_resumed {
                let bb = &bars[bi];
                push_obj(
                    &mut objects,
                    &mut next_id,
                    "swing_low",
                    vec![hl.price],
                    vec![hl.time],
                    format!(
                        "HL swing low {} broken by close {} - the break that resumes the downtrend",
                        cite(symbol, hl.price, hl.time),
                        cite(symbol, bb.close, bb.time)
                    ),
                );
            }
        }
    }
    if trend == Trend::Up {
        if let Some(lh) = dec_highs.last() {
            if let Some(bi) = up_resumed {
                let bb = &bars[bi];
                push_obj(
                    &mut objects,
                    &mut next_id,
                    "swing_high",
                    vec![lh.price],
                    vec![lh.time],
                    format!(
                        "LH swing high {} broken by close {} - the break that resumes the uptrend",
                        cite(symbol, lh.price, lh.time),
                        cite(symbol, bb.close, bb.time)
                    ),
                );
            }
        }
    }

    // Trigger at a level/trendline (last 30 bars).
    let prox_tol = (6.0 * pip).max(avg_range(bars, 14) * 0.35);
    let trigger = if buy || sell {
        find_trigger(
            bars,
            sell,
            resistance.map(|l| l.price),
            support.map(|l| l.price),
            line_pair.as_ref().map(|(a, b)| (a, b)),
            prox_tol,
            30,
        )
    } else {
        None
    };
    if let Some((ti, pat, lv_price, lv_kind, inside_idx)) = trigger.clone() {
        let tb = &bars[ti];
        let extreme = if pat.is_sell() { tb.high } else { tb.low };
        let inside_txt = inside_idx.map_or_else(String::new, |ii| {
            let ib = &bars[ii];
            format!(
                " inside bar {} (high {} low {})",
                format_bar_time(ib.time),
                p(symbol, ib.high),
                p(symbol, ib.low)
            )
        });
        push_obj(
            &mut objects,
            &mut next_id,
            "trigger",
            vec![extreme],
            vec![tb.time],
            format!(
                "{} at {lv_kind} {}: bar {} (open {} high {} low {} close {}){inside_txt}",
                pat.name(),
                p(symbol, lv_price),
                format_bar_time(tb.time),
                p(symbol, tb.open),
                p(symbol, tb.high),
                p(symbol, tb.low),
                p(symbol, tb.close)
            ),
        );
        let _ = extreme;
    }

    // Trade: with-trend only, SL beyond the invalidating swing, TP at the
    // next opposite level, min 1:1.5 RR (price action), else null+reason.
    let mut trade: Option<ExplainedTrade> = None;
    let mut no_trade: Option<String> = None;
    if trend == Trend::Range {
        no_trade = Some(format!(
            "No trade: trend is range ({}) - direction is with-trend only, and the last close {} has no proven HH/HL or LH/LL sequence behind it",
            if bias_reason.len() > 120 {
                format!("{}...", bias_reason.chars().take(117).collect::<String>())
            } else {
                bias_reason.clone()
            },
            cite(symbol, last.close, last.time)
        ));
    } else if trigger.is_none() {
        no_trade = Some(format!(
            "No trade: no pin bar / engulfing / inside-bar break at a level or the trendline in the last 30 bars before the last close {}",
            cite(symbol, last.close, last.time)
        ));
    } else {
        let (ti, pat, _lv, _kind, _inside) = trigger.expect("trigger checked");
        let tb = &bars[ti];
        let entry = tb.close;
        let buffer = 2.0 * pip;
        if sell {
            // SL beyond the invalidating swing: highest swing high at/after
            // the resistance cluster that formed the level (cite it).
            let inv_swing = resistance
                .and_then(|lv| lv.reactions.iter().max_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal)))
                .or_else(|| swings.iter().rev().find(|s| s.kind == "high"));
            let sl = inv_swing.map_or(entry + buffer, |s| s.price + buffer);
            let tp_level = support;
            match (inv_swing, tp_level) {
                (Some(sw), Some(lv)) if lv.price < entry && sl > entry => {
                    let rr = crate::reward_risk(entry, sl, lv.price);
                    if rr < 1.5 {
                        no_trade = Some(format!(
                            "No trade: RR {rr:.2} < 1.5 - entry {} (trigger close {}) to support {} is {} pips against risk {} pips to SL {} beyond swing high {}",
                            p(symbol, entry),
                            cite(symbol, entry, tb.time),
                            cite(symbol, lv.price, lv.reactions[0].time),
                            crate::pips_between(symbol, entry, lv.price),
                            crate::pips_between(symbol, entry, sl),
                            p(symbol, sl),
                            cite(symbol, sw.price, sw.time)
                        ));
                    } else if last.close <= lv.price {
                        no_trade = Some(format!(
                            "No trade: target {} was already reached - last close {} is at/below it, so the setup is stale",
                            cite(symbol, lv.price, lv.reactions[0].time),
                            cite(symbol, last.close, last.time)
                        ));
                    } else {
                        let risk_pips = crate::pips_between(symbol, entry, sl);
                        let reward_pips = crate::pips_between(symbol, entry, lv.price);
                        let _ = (risk_pips, reward_pips);
                        trade = Some(ExplainedTrade {
                            side: "sell".to_string(),
                            entry,
                            stop_loss: sl,
                            take_profit: lv.price,
                            rr,
                            entry_reason: format!(
                                "Sell at the {} trigger close {} - {} rejected the {}",
                                pat.name(),
                                cite(symbol, entry, tb.time),
                                format_bar_time(tb.time),
                                _kind
                            ),
                            sl_reason: format!(
                                "SL {} is beyond the invalidating swing high {} (+2 pips buffer); a close above it rewrites the lower-highs sequence",
                                p(symbol, sl),
                                cite(symbol, sw.price, sw.time)
                            ),
                            tp_reason: format!(
                                "TP {} is the next support level ({} reactions: {})",
                                p(symbol, lv.price),
                                lv.reactions.len(),
                                lv.reactions
                                    .iter()
                                    .map(|s| cite(symbol, s.price, s.time))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        });
                    }
                }
                _ => {
                    no_trade = Some(format!(
                        "No trade: no support level below the trigger close {} to target (nearest support is at/above entry), so RR cannot reach 1.5",
                        cite(symbol, entry, tb.time)
                    ));
                }
            }
        } else {
            // Buy mirror.
            let inv_swing = support
                .and_then(|lv| lv.reactions.iter().min_by(|a, b| a.price.partial_cmp(&b.price).unwrap_or(std::cmp::Ordering::Equal)))
                .or_else(|| swings.iter().rev().find(|s| s.kind == "low"));
            let sl = inv_swing.map_or(entry - buffer, |s| s.price - buffer);
            let tp_level = resistance;
            match (inv_swing, tp_level) {
                (Some(sw), Some(lv)) if lv.price > entry && sl < entry => {
                    let rr = crate::reward_risk(entry, sl, lv.price);
                    let _ = pat;
                    if rr < 1.5 {
                        no_trade = Some(format!(
                            "No trade: RR {rr:.2} < 1.5 - entry {} (trigger close {}) to resistance {} against risk {} pips to SL {} beyond swing low {}",
                            p(symbol, entry),
                            cite(symbol, entry, tb.time),
                            cite(symbol, lv.price, lv.reactions[0].time),
                            crate::pips_between(symbol, entry, sl),
                            p(symbol, sl),
                            cite(symbol, sw.price, sw.time)
                        ));
                    } else if last.close >= lv.price {
                        no_trade = Some(format!(
                            "No trade: target {} was already reached - last close {} is at/above it, so the setup is stale",
                            cite(symbol, lv.price, lv.reactions[0].time),
                            cite(symbol, last.close, last.time)
                        ));
                    } else {
                        trade = Some(ExplainedTrade {
                            side: "buy".to_string(),
                            entry,
                            stop_loss: sl,
                            take_profit: lv.price,
                            rr,
                            entry_reason: format!(
                                "Buy at the {} trigger close {} at the {}",
                                pat.name(),
                                cite(symbol, entry, tb.time),
                                _kind
                            ),
                            sl_reason: format!(
                                "SL {} is beyond the invalidating swing low {} (-2 pips buffer)",
                                p(symbol, sl),
                                cite(symbol, sw.price, sw.time)
                            ),
                            tp_reason: format!(
                                "TP {} is the next resistance level ({} reactions: {})",
                                p(symbol, lv.price),
                                lv.reactions.len(),
                                lv.reactions
                                    .iter()
                                    .map(|s| cite(symbol, s.price, s.time))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        });
                    }
                }
                _ => {
                    no_trade = Some(format!(
                        "No trade: no resistance level above the trigger close {} to target, so RR cannot reach 1.5",
                        cite(symbol, entry, tb.time)
                    ));
                }
            }
        }
    }

    if let Some(t) = &trade {
        push_obj(
            &mut objects,
            &mut next_id,
            "trade",
            vec![t.entry, t.stop_loss, t.take_profit],
            vec![last.time],
            format!(
                "{} plan: entry {} SL {} TP {} = 1:{:.2}R as of the last bar {} (see entry/SL/TP reasons in the trade block)",
                t.side,
                p(symbol, t.entry),
                p(symbol, t.stop_loss),
                p(symbol, t.take_profit),
                t.rr,
                format_bar_time(last.time)
            ),
        );
    }

    let invalidation = if sell {
        let lvl = resistance.map_or(last.close, |l| l.price);
        let t = resistance.map_or(last.time, |l| l.reactions.last().map_or(last.time, |s| s.time));
        format!(
            "Sell bias invalidated by a close above resistance {} (last reaction {}); last close {}",
            p(symbol, lvl),
            format_bar_time(t),
            cite(symbol, last.close, last.time)
        )
    } else if buy {
        let lvl = support.map_or(last.close, |l| l.price);
        let t = support.map_or(last.time, |l| l.reactions.last().map_or(last.time, |s| s.time));
        format!(
            "Buy bias invalidated by a close below support {} (last reaction {}); last close {}",
            p(symbol, lvl),
            format_bar_time(t),
            cite(symbol, last.close, last.time)
        )
    } else {
        let last_high = highs.last();
        let last_low = lows.last();
        match (last_high, last_low) {
            (Some(h), Some(l)) => format!(
                "No directional bias to invalidate: range holds while closes stay between swing low {} and swing high {}; last close {}",
                cite(symbol, l.price, l.time),
                cite(symbol, h.price, h.time),
                cite(symbol, last.close, last.time)
            ),
            _ => format!(
                "No directional bias to invalidate; last close {}",
                cite(symbol, last.close, last.time)
            ),
        }
    };

    Analysis {
        method: AnalysisMethod::PriceAction,
        bias: bias.to_string(),
        bias_reason,
        objects,
        trade,
        no_trade_reason: no_trade,
        invalidation,
    }
}

// ---------------------------------------------------------------------------
// SMC
// ---------------------------------------------------------------------------

fn analyse_smc(symbol: &str, bars: &[Bar], lookback: usize) -> Analysis {
    let pip = pip_size(symbol, bars.last().map(|b| b.close).unwrap_or(1.0));
    let swings = detect_swings(bars, lookback);
    let events = classify_breaks(bars, lookback);
    let last_bar = bars.last().expect("non-empty");
    let mut objects: Vec<AnalysedObject> = Vec::new();
    let mut next_id = 1usize;
    let push_obj = |objects: &mut Vec<AnalysedObject>,
                        next_id: &mut usize,
                        kind: &str,
                        prices: Vec<f64>,
                        times: Vec<i64>,
                        reason: String| {
        objects.push(obj(*next_id, kind, prices, times, reason));
        *next_id += 1;
    };

    let Some(ev) = events.last().cloned() else {
        // No structure break: still explain what the engine can see.
        let fvgs = find_fvgs(bars);
        if let Some(f) = fvgs.iter().rev().find(|f| !f.filled) {
            push_obj(
                &mut objects,
                &mut next_id,
                "fvg",
                vec![f.lo, f.hi],
                vec![bars[f.first_idx].time, bars[f.last_idx].time],
                format!(
                    "Unfilled {} FVG {}..{} from bars {}",
                    f.direction,
                    p(symbol, f.lo),
                    p(symbol, f.hi),
                    fvg_cites(symbol, bars, f)
                ),
            );
        }
        return Analysis {
            method: AnalysisMethod::Smc,
            bias: "none".to_string(),
            bias_reason: format!(
                "No bias: no close broke a confirmed swing in the analysed slice; last close {}",
                cite(symbol, last_bar.close, last_bar.time)
            ),
            objects,
            trade: None,
            no_trade_reason: Some(
                "No trade: no BOS/CHoCH break to anchor an order block".to_string(),
            ),
            invalidation: format!(
                "No bias to invalidate; last close {}",
                cite(symbol, last_bar.close, last_bar.time)
            ),
        };
    };

    let bullish = ev.direction == "up";
    let bias = if bullish { "buy" } else { "sell" };
    let kind_word = if ev.kind == "bos" { "BOS" } else { "CHoCH" };
    let prior_txt = match &ev.prior_direction {
        None => "first recorded break, establishing the trend".to_string(),
        Some(d) if *d == ev.direction => format!(
            "continuation: the prior break was also {d} ({}), so this is a BOS, not a reversal",
            events
                .iter()
                .rev()
                .nth(1)
                .map_or_else(String::new, |e| format_bar_time(e.break_time))
        ),
        Some(d) => format!("first break against the prior {d} trend, so this is a CHoCH"),
    };
    let bias_reason = format!(
        "{kind_word} {}: bar {} closed {} through {} swing {} - {prior_txt}",
        ev.direction,
        format_bar_time(ev.break_time),
        p(symbol, ev.break_close),
        if bullish { "high" } else { "low" },
        cite(symbol, ev.swing_price, ev.swing_time)
    );

    push_obj(
        &mut objects,
        &mut next_id,
        &ev.kind.clone(),
        vec![ev.swing_price],
        vec![ev.swing_time, ev.break_time],
        format!(
            "{kind_word}: close {} ({}) broke the {} swing {} - {prior_txt}",
            p(symbol, ev.break_close),
            format_bar_time(ev.break_time),
            if bullish { "high" } else { "low" },
            cite(symbol, ev.swing_price, ev.swing_time)
        ),
    );

    // Leg origin: latest opposite swing at/before the break.
    let origin = swings
        .iter()
        .filter(|s| {
            s.kind == if bullish { "low" } else { "high" }
                && idx_of(bars, s.time).is_some_and(|i| i <= ev.break_idx)
        })
        .max_by_key(|s| s.time)
        .cloned();
    let (leg_start, deal_lo, deal_hi, origin_txt) = match &origin {
        Some(o) => {
            let oi = idx_of(bars, o.time).unwrap_or(0);
            let slice = &bars[oi..=ev.break_idx.min(bars.len() - 1)];
            let hi = slice.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max);
            let lo = slice.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
            let (dlo, dhi) = if bullish { (o.price, hi) } else { (lo, o.price) };
            (
                oi,
                dlo,
                dhi,
                format!(
                    "origin swing {} {}; dealing range {}..{} to the break-bar extreme {} ({})",
                    if bullish { "low" } else { "high" },
                    cite(symbol, o.price, o.time),
                    p(symbol, dlo),
                    p(symbol, dhi),
                    p(symbol, if bullish { hi } else { lo }),
                    format_bar_time(bars[ev.break_idx].time)
                ),
            )
        }
        None => (ev.break_idx.saturating_sub(1), last_bar.low, last_bar.high, String::new()),
    };

    // Order block.
    let pick = pick_order_block(symbol, bars, ev.break_idx, leg_start, bullish);
    let mut ob_reason_extra = String::new();
    if let Some(pk) = &pick {
        if !pk.rejected.is_empty() {
            ob_reason_extra = format!(" Picked over nearer candidates: {}.", pk.rejected.join("; "));
        }
    }
    let (entry_price, sl_price) = match &pick {
        Some(pk) => {
            let b = &bars[pk.bar_index];
            let edge = if bullish { pk.to_price } else { pk.from_price };
            let sl = if bullish {
                pk.from_price - 2.0 * pip
            } else {
                pk.to_price + 2.0 * pip
            };
            let fvg_txt = match &pk.fvg {
                Some(f) => format!(
                    " The leg left a {} FVG {}..{} (bars {}){}.",
                    f.direction,
                    p(symbol, f.lo),
                    p(symbol, f.hi),
                    fvg_cites(symbol, bars, f),
                    if f.filled {
                        " (since filled)"
                    } else {
                        " (still unfilled)"
                    }
                ),
                None => String::new(),
            };
            push_obj(
                &mut objects,
                &mut next_id,
                "order_block",
                vec![pk.from_price, pk.to_price],
                vec![pk.time],
                format!(
                    "{} order block = last {} candle before the {} impulse: bar {} (open {} high {} low {} close {}) gives zone {}..{} (body-to-wick).{fvg_txt}{ob_reason_extra} Unmitigated: no bar after the break closed beyond the far edge {}.",
                    if bullish { "Bullish (demand)" } else { "Bearish (supply)" },
                    if bullish { "down" } else { "up" },
                    ev.direction,
                    format_bar_time(b.time),
                    p(symbol, b.open),
                    p(symbol, b.high),
                    p(symbol, b.low),
                    p(symbol, b.close),
                    p(symbol, pk.from_price),
                    p(symbol, pk.to_price),
                    p(symbol, if bullish { pk.from_price } else { pk.to_price })
                ),
            );
            // Associated FVG as its own drawn object.
            if let Some(f) = &pk.fvg {
                push_obj(
                    &mut objects,
                    &mut next_id,
                    "fvg",
                    vec![f.lo, f.hi],
                    vec![bars[f.first_idx].time, bars[f.last_idx].time],
                    format!(
                        "{} FVG {}..{} from bars {}; {}",
                        f.direction,
                        p(symbol, f.lo),
                        p(symbol, f.hi),
                        fvg_cites(symbol, bars, f),
                        if f.filled {
                            "filled by a later bar"
                        } else {
                            "unfilled at the last bar"
                        }
                    ),
                );
            }
            (Some(edge), Some(sl))
        }
        None => (None, None),
    };

    // Liquidity: equal highs/lows (2-pip tolerance) on the target side, or
    // the most recent swept swing.
    let liq = find_liquidity(symbol, bars, &swings, bullish, pip);
    if let Some((price, times, reason)) = &liq {
        push_obj(
            &mut objects,
            &mut next_id,
            "liquidity",
            vec![*price],
            times.clone(),
            reason.clone(),
        );
    }

    // Premium / discount vs the dealing range of the leg.
    let mut pd_ok = false;
    let mut pd_pct = 0.0f64;
    if let Some(entry) = entry_price {
        let span = deal_hi - deal_lo;
        pd_pct = if span > 0.0 {
            (entry - deal_lo) / span * 100.0
        } else {
            0.0
        };
        pd_ok = if bullish { pd_pct < 50.0 } else { pd_pct > 50.0 };
        push_obj(
            &mut objects,
            &mut next_id,
            "premium_discount",
            vec![deal_lo, deal_hi],
            vec![
                origin.as_ref().map_or(ev.swing_time, |o| o.time),
                ev.break_time,
            ],
            format!(
                "Entry {} sits at {pd_pct:.0}% of the dealing range {}..{} ({origin_txt}): {} - {}s {} in the {}",
                p(symbol, entry),
                p(symbol, deal_lo),
                p(symbol, deal_hi),
                if pd_ok {
                    "the right side of the range"
                } else {
                    "the wrong side of the range"
                },
                if bullish { "buy" } else { "sell" },
                "only",
                if bullish { "discount" } else { "premium" }
            ),
        );
    }

    // Trade.
    let mut trade: Option<ExplainedTrade> = None;
    let mut no_trade: Option<String> = None;
    match (&pick, entry_price, sl_price) {
        (None, _, _) => {
            no_trade = Some(format!(
                "No trade: no valid order block for the {} leg ending {} - every opposite-colour candidate before the break was mitigated or had no FVG in its leg",
                ev.direction,
                format_bar_time(ev.break_time)
            ));
        }
        (Some(_), _, _) if !pd_ok => {
            no_trade = Some(format!(
                "No trade: entry {} is at {pd_pct:.0}% of the dealing range {}..{} - {}s are only taken in the {}",
                p(symbol, entry_price.unwrap_or(0.0)),
                p(symbol, deal_lo),
                p(symbol, deal_hi),
                if bullish { "buy" } else { "sell" },
                if bullish { "discount (<50%)" } else { "premium (>50%)" }
            ));
        }
        (Some(pk), Some(entry), Some(sl)) => {
            let tp_swing = opposite_unbroken_swing(bars, &swings, bullish, entry);
            match tp_swing {
                None => {
                    no_trade = Some(format!(
                        "No trade: no unbroken opposite swing beyond the OB entry {} to target",
                        p(symbol, entry)
                    ));
                }
                Some(sw) => {
                    let tp = sw.price;
                    let rr = crate::reward_risk(entry, sl, tp);
                    let stale = if bullish {
                        last_bar.close >= tp
                    } else {
                        last_bar.close <= tp
                    };
                    if rr < 2.0 {
                        no_trade = Some(format!(
                            "No trade: RR {rr:.2} < 2.0 - entry {} at the OB edge to TP {} (opposite swing {}) against {} pips of risk to SL {}",
                            p(symbol, entry),
                            p(symbol, tp),
                            cite(symbol, sw.price, sw.time),
                            crate::pips_between(symbol, entry, sl),
                            p(symbol, sl)
                        ));
                    } else if stale {
                        no_trade = Some(format!(
                            "No trade: target {} was already reached - last close {} is beyond it, so the OB entry is stale",
                            cite(symbol, tp, sw.time),
                            cite(symbol, last_bar.close, last_bar.time)
                        ));
                    } else {
                        let ob_bar = &bars[pk.bar_index];
                        trade = Some(ExplainedTrade {
                            side: bias.to_string(),
                            entry,
                            stop_loss: sl,
                            take_profit: tp,
                            rr,
                            entry_reason: format!(
                                "Entry at the near edge {} of the {} order block formed by bar {} (zone {}..{}); a pullback into the block fills here",
                                p(symbol, entry),
                                if bullish { "bullish" } else { "bearish" },
                                format_bar_time(ob_bar.time),
                                p(symbol, pk.from_price),
                                p(symbol, pk.to_price)
                            ),
                            sl_reason: format!(
                                "SL {} sits beyond the OB far edge {} from bar {} (2 pips buffer); a close beyond it mitigates/invalidates the block",
                                p(symbol, sl),
                                p(symbol, if bullish { pk.from_price } else { pk.to_price }),
                                format_bar_time(ob_bar.time)
                            ),
                            tp_reason: format!(
                                "TP {} is the nearest unbroken opposite {} swing {} - the opposing liquidity target for this leg",
                                p(symbol, tp),
                                if bullish { "high" } else { "low" },
                                cite(symbol, sw.price, sw.time)
                            ),
                        });
                    }
                }
            }
        }
        _ => {}
    }
    if let Some(t) = &trade {
        let ob_time = pick.as_ref().map_or(ev.break_time, |pk| pk.time);
        push_obj(
            &mut objects,
            &mut next_id,
            "trade",
            vec![t.entry, t.stop_loss, t.take_profit],
            vec![ob_time, last_bar.time],
            format!(
                "{} plan from the {} OB (block bar {}): entry {} SL {} TP {} = 1:{:.2}R as of {}",
                t.side,
                ev.kind,
                format_bar_time(ob_time),
                p(symbol, t.entry),
                p(symbol, t.stop_loss),
                p(symbol, t.take_profit),
                t.rr,
                format_bar_time(last_bar.time)
            ),
        );
    }

    let invalidation = match &pick {
        Some(pk) => format!(
            "{} bias invalidated by a close beyond the OB far edge {} (block bar {}); last close {}",
            if bullish { "Buy" } else { "Sell" },
            p(symbol, if bullish { pk.from_price } else { pk.to_price }),
            format_bar_time(pk.time),
            cite(symbol, last_bar.close, last_bar.time)
        ),
        None => format!(
            "{} bias invalidated by a close back through the broken swing {}; last close {}",
            if bullish { "Buy" } else { "Sell" },
            cite(symbol, ev.swing_price, ev.swing_time),
            cite(symbol, last_bar.close, last_bar.time)
        ),
    };

    Analysis {
        method: AnalysisMethod::Smc,
        bias: bias.to_string(),
        bias_reason,
        objects,
        trade,
        no_trade_reason: no_trade,
        invalidation,
    }
}

/// Equal highs/lows within 2 pips on the target side (most recent pair),
/// else the most recent swept swing. Returns `(price, times, reason)`.
fn find_liquidity(
    symbol: &str,
    bars: &[Bar],
    swings: &[Swing],
    bullish: bool,
    pip: f64,
) -> Option<(f64, Vec<i64>, String)> {
    let tol = 2.0 * pip;
    let kind = if bullish { "high" } else { "low" };
    let side: Vec<&Swing> = swings.iter().filter(|s| s.kind == kind).collect();
    // Most recent equal pair within tolerance: maximise the second swing's
    // position first, then minimise the price difference.
    let mut best_pair: Option<(&Swing, &Swing)> = None;
    for bi in (1..side.len()).rev() {
        let b = side[bi];
        let mut best_a: Option<&Swing> = None;
        for a in &side[..bi] {
            let diff = (a.price - b.price).abs();
            let better = best_a.map_or(true, |cur| diff < (cur.price - b.price).abs());
            if diff <= tol && better {
                best_a = Some(a);
            }
        }
        if let Some(a) = best_a {
            best_pair = Some((a, b));
            break;
        }
    }
    if let Some((a, b)) = best_pair {
            let lvl = (a.price + b.price) / 2.0;
            // First close through the pair after the second swing.
            let sweep = bars.iter().skip_while(|x| x.time <= b.time).find(|x| {
                if bullish {
                    x.close > a.price.max(b.price)
                } else {
                    x.close < a.price.min(b.price)
                }
            });
            let sweep_txt = match sweep {
                Some(s) => format!(
                    "; taken out by the close {}",
                    cite(symbol, s.close, s.time)
                ),
                None => "; not yet taken out by a close".to_string(),
            };
            let diff_pips = (a.price - b.price).abs() / pip.max(1e-12);
            return Some((
                lvl,
                vec![a.time, b.time],
                format!(
                    "Equal {}s {} and {} ({diff_pips:.1} pips apart) - resting {}-side liquidity{sweep_txt}",
                    if bullish { "high" } else { "low" },
                    cite(symbol, a.price, a.time),
                    cite(symbol, b.price, b.time),
                    if bullish { "buy" } else { "sell" }
                ),
            ));
    }
    // Swept swing: wicked beyond but closed back inside, most recent.
    for s in side.iter().rev() {
        if let Some(si) = idx_of(bars, s.time) {
            if let Some(bar) = bars[si + 1..].iter().find(|x| {
                if bullish {
                    x.high > s.price && x.close <= s.price
                } else {
                    x.low < s.price && x.close >= s.price
                }
            }) {
                return Some((
                    s.price,
                    vec![s.time, bar.time],
                    format!(
                        "Swept {} {}: bar {} wicked to {} but closed back at {}",
                        kind,
                        cite(symbol, s.price, s.time),
                        format_bar_time(bar.time),
                        p(symbol, if bullish { bar.high } else { bar.low }),
                        p(symbol, bar.close)
                    ),
                ));
            }
        }
    }
    None
}

/// Nearest swing extreme in the profit direction that no later close has
/// broken (the opposite liquidity target).
pub(crate) fn opposite_unbroken_swing(
    bars: &[Bar],
    swings: &[Swing],
    bullish: bool,
    entry: f64,
) -> Option<Swing> {
    let kind = if bullish { "high" } else { "low" };
    let mut best: Option<Swing> = None;
    for s in swings.iter().filter(|s| s.kind == kind) {
        let beyond = if bullish { s.price > entry } else { s.price < entry };
        if !beyond {
            continue;
        }
        let si = idx_of(bars, s.time).unwrap_or(0);
        let broken = bars[si + 1..].iter().any(|b| {
            if bullish {
                b.close > s.price
            } else {
                b.close < s.price
            }
        });
        if broken {
            continue;
        }
        let better = match &best {
            None => true,
            Some(cur) => {
                if bullish {
                    s.price < cur.price
                } else {
                    s.price > cur.price
                }
            }
        };
        if better {
            best = Some(s.clone());
        }
    }
    best
}

// ---------------------------------------------------------------------------
// smc-lite (default) explanation of the legacy overlays
// ---------------------------------------------------------------------------

fn analyse_smc_lite(symbol: &str, bars: &[Bar], detected: &Detected) -> Analysis {
    let last_bar = bars.last().expect("non-empty");
    let mut objects: Vec<AnalysedObject> = Vec::new();
    let mut next_id = 1usize;
    let push_obj = |objects: &mut Vec<AnalysedObject>,
                        next_id: &mut usize,
                        kind: &str,
                        prices: Vec<f64>,
                        times: Vec<i64>,
                        reason: String| {
        objects.push(obj(*next_id, kind, prices, times, reason));
        *next_id += 1;
    };

    let mut bias = "none";
    let mut bias_reason = format!(
        "No legacy structure: no trend tail and no BOS in the shown slice; last close {}",
        cite(symbol, last_bar.close, last_bar.time)
    );
    if let Some(t) = &detected.trend {
        if t.direction == "down" {
            bias = "sell";
        } else {
            bias = "buy";
        }
        let list = t
            .points
            .iter()
            .map(|pt| cite(symbol, pt.price, pt.time))
            .collect::<Vec<_>>()
            .join(", ");
        bias_reason = format!(
            "Legacy {} trend through {}; last close {}",
            t.direction,
            list,
            cite(symbol, last_bar.close, last_bar.time)
        );
        if t.points.len() >= 2 {
            let (a, b) = (
                t.points.first().expect("points"),
                t.points.last().expect("points"),
            );
            push_obj(
                &mut objects,
                &mut next_id,
                "trendline",
                t.points.iter().map(|pt| pt.price).collect(),
                t.points.iter().map(|pt| pt.time).collect(),
                format!(
                    "Legacy trendline through the {} trend swings {} .. {} (smc-lite overlay)",
                    t.points.len(),
                    cite(symbol, a.price, a.time),
                    cite(symbol, b.price, b.time)
                ),
            );
        }
    }
    if let Some(bos) = &detected.bos {
        if bias == "none" {
            bias = if bos.direction == "down" { "sell" } else { "buy" };
            bias_reason = format!(
                "Legacy BOS {}: close {} broke swing {}",
                bos.direction,
                cite(symbol, bos.price, bos.time),
                cite(symbol, bos.swing_price, bos.swing_time)
            );
        }
        push_obj(
            &mut objects,
            &mut next_id,
            "bos",
            vec![bos.swing_price],
            vec![bos.swing_time, bos.time],
            format!(
                "Legacy BOS {}: the close at {} broke swing {} (smc-lite overlay)",
                bos.direction,
                format_bar_time(bos.time),
                cite(symbol, bos.swing_price, bos.swing_time)
            ),
        );
    }
    if let Some(z) = &detected.auto_zone {
        push_obj(
            &mut objects,
            &mut next_id,
            if z.kind == "supply" {
                "supply_zone"
            } else {
                "demand_zone"
            },
            vec![z.from_price, z.to_price],
            vec![z.time],
            format!(
                "Legacy {} zone {}..{} from swing bar {} (body-to-wick of the trend swing {}); smc-lite overlay, not a validated order block",
                z.kind,
                p(symbol, z.from_price),
                p(symbol, z.to_price),
                format_bar_time(z.time),
                cite(symbol, z.swing_price, z.swing_time)
            ),
        );
    }

    let invalidation = match &detected.bos {
        Some(bos) => format!(
            "Legacy bias invalidated by a close back through the BOS swing {}; last close {}",
            cite(symbol, bos.swing_price, bos.swing_time),
            cite(symbol, last_bar.close, last_bar.time)
        ),
        None => format!(
            "No legacy bias to invalidate; last close {}",
            cite(symbol, last_bar.close, last_bar.time)
        ),
    };

    Analysis {
        method: AnalysisMethod::SmcLite,
        bias: bias.to_string(),
        bias_reason,
        objects,
        trade: None,
        no_trade_reason: Some(
            "No trade: smc_lite is the legacy display overlay - set \"method\": \"smc\" or \"price_action\" for a justified trade plan"
                .to_string(),
        ),
        invalidation,
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Analyse `bars` (already the slice to draw) for a spec's method, reusing
/// `detected` for the smc-lite explanation.
#[must_use]
pub fn analyse_bars(
    symbol: &str,
    method: AnalysisMethod,
    bars: &[Bar],
    lookback: usize,
    detected: Option<&Detected>,
) -> Analysis {
    match method {
        AnalysisMethod::PriceAction => analyse_price_action(symbol, bars, lookback),
        AnalysisMethod::Smc => analyse_smc(symbol, bars, lookback),
        AnalysisMethod::SmcLite => {
            let owned;
            let det = match detected {
                Some(d) => d,
                None => {
                    owned = crate::detect(bars, lookback);
                    &owned
                }
            };
            let a = analyse_smc_lite(symbol, bars, det);
            // `owned` drops here only after `a` is built from owned data.
            a
        }
    }
}

/// Analyse for a full spec over the exact slice the renderer will draw
/// (normalised; last 110 bars in hark style).
#[must_use]
pub fn analyse_spec(spec: &ChartSpec, bars: &[Bar]) -> (Analysis, Detected) {
    let norm = crate::normalise_bars(bars);
    let shown: &[Bar] = if spec.style == crate::ChartStyle::Hark {
        let start = norm.len().saturating_sub(crate::HARK_SHOWN_BARS);
        // Leak-free: analyse on the owned normalisation via a re-slice in
        // the caller-safe way below (norm lives for this call).
        &norm[start..]
    } else {
        &norm[..]
    };
    let lb = spec.effective_lookback();
    let detected = if spec.style == crate::ChartStyle::Hark {
        crate::detect_hark(shown, lb)
    } else {
        crate::detect(shown, lb)
    };
    let analysis = analyse_bars(&spec.symbol, spec.method, shown, lb, Some(&detected));
    (analysis, detected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bias_sequence_phrases_follow_direction() {
        let swing = |price: f64, time: i64| Swing {
            kind: "low".to_string(),
            label: "HL".to_string(),
            price,
            time,
        };
        let rising = vec![swing(1.0, 1), swing(1.1, 2), swing(1.2, 3)];
        let falling = vec![swing(1.2, 1), swing(1.1, 2), swing(1.0, 3)];
        let mixed = vec![swing(1.0, 1), swing(1.2, 2), swing(1.1, 3)];
        assert_eq!(lows_phrase(&rising), "lows");
        assert_eq!(lows_phrase(&falling), "lower lows");
        assert_eq!(lows_phrase(&mixed), "lows");
        assert_eq!(highs_phrase(&rising), "higher highs");
        assert_eq!(highs_phrase(&falling), "highs");
        assert_eq!(highs_phrase(&mixed), "highs");
    }
    use crate::{detect_hark, Bar};

    fn bar(i: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
        Bar {
            time: 1_700_000_000 + i * 3600,
            open: o,
            high: h,
            low: l,
            close: c,
        }
    }

    /// Bullish leg: candidates idx10 (last down before leg) — in the
    /// mitigated variant a post-break bar closes below its zone low, so
    /// the picker must fall back to idx8. FVG window bars 11/12/13.
    fn ob_series(mitigate: bool) -> Vec<Bar> {
        vec![
            bar(0, 1.1000, 1.1010, 1.0990, 1.1005),
            bar(1, 1.1005, 1.1020, 1.1000, 1.1015), // swing high 1.1020
            bar(2, 1.1015, 1.1018, 1.1000, 1.1002),
            bar(3, 1.1002, 1.1006, 1.0980, 1.0985),
            bar(4, 1.0985, 1.0990, 1.0960, 1.0965),
            bar(5, 1.0965, 1.0985, 1.0962, 1.0980),
            bar(6, 1.0980, 1.0995, 1.0975, 1.0990),
            bar(7, 1.0990, 1.1000, 1.0988, 1.0995),
            // idx8: earlier down candle, zone low 1.0970 body-bot 1.0975
            bar(8, 1.0995, 1.0998, 1.0970, 1.0975),
            bar(9, 1.0975, 1.0988, 1.0972, 1.0985),
            // idx10: last down candle before impulse, zone [1.0982, 1.0988]
            bar(10, 1.0992, 1.0995, 1.0982, 1.0988),
            // idx11: up candle that dips through idx10 zone (pre-break
            // context), high 1.0995 (the FVG anchor)
            bar(11, 1.0980, 1.0995, 1.0980, 1.0990),
            // idx12/13: bullish FVG window 11/12/13 (low13 1.1000 > high11 1.0995)
            bar(12, 1.0985, 1.1008, 1.0996, 1.1005),
            bar(13, 1.1005, 1.1018, 1.1000, 1.1015),
            bar(14, 1.1015, 1.1028, 1.1012, 1.1025),
            bar(15, 1.1025, 1.1035, 1.1022, 1.1032),
            // idx16: break bar (close above swing high 1.1020)
            bar(16, 1.1032, 1.1040, 1.1030, 1.1038),
            // idx17: post-break mitigation bar (only when requested)
            if mitigate {
                bar(17, 1.1038, 1.1042, 1.0978, 1.0980)
            } else {
                bar(17, 1.1038, 1.1045, 1.1035, 1.1042)
            },
        ]
    }

    #[test]
    fn ob_picker_selects_last_opposite_candle() {
        let bars = ob_series(false);
        let pick = pick_order_block("EURUSD", &bars, 16, 8, true).expect("valid OB");
        assert_eq!(pick.bar_index, 10, "last down candle before the leg");
        assert!((pick.from_price - 1.0982).abs() < 1e-12);
        assert!((pick.to_price - 1.0988).abs() < 1e-12);
        let fvg = pick.fvg.expect("FVG validates the block");
        assert_eq!(fvg.direction, "bullish");
        assert_eq!(fvg.first_idx, 10);
    }

    #[test]
    fn ob_picker_rejects_mitigated_candidate() {
        let bars = ob_series(true);
        let pick = pick_order_block("EURUSD", &bars, 16, 8, true).expect("earlier valid OB");
        assert_eq!(pick.bar_index, 8, "mitigated idx10 skipped for idx8");
        assert!(
            pick.rejected.iter().any(|r| r.contains("mitigated")),
            "rejection cites mitigation: {:?}",
            pick.rejected
        );
    }

    fn anchor_series(anchors: &[(usize, f64)], n: usize) -> Vec<Bar> {
        let mut bars = Vec::new();
        for i in 0..n {
            let mut price = anchors[anchors.len() - 1].1;
            for w in anchors.windows(2) {
                if i >= w[0].0 && i <= w[1].0 {
                    let t = (i - w[0].0) as f64 / (w[1].0 - w[0].0) as f64;
                    price = w[0].1 + (w[1].1 - w[0].1) * t;
                    break;
                }
            }
            let o = price;
            let c = price + 0.0003 * ((i as f64) * 0.7).sin();
            bars.push(Bar {
                time: 1_700_000_000 + i as i64 * 3600,
                open: o,
                high: price.max(c) + 0.0004,
                low: price.min(c) - 0.0004,
                close: c,
            });
            let _ = &mut bars;
        }
        bars
    }

    #[test]
    fn bos_then_choch_classification() {
        // Uptrend (HH/HL) breaking swing highs, then a drop through the
        // last HL swing low: BOS up events, then one CHoCH down.
        let bars = anchor_series(
            &[
                (0, 1.1000),
                (15, 1.1200),
                (30, 1.1050),
                (45, 1.1300),
                (60, 1.1150),
                (75, 1.1400),
                (90, 1.1000),
            ],
            95,
        );
        let events = classify_breaks(&bars, 3);
        assert!(!events.is_empty(), "expected structure events");
        assert!(
            events.iter().any(|e| e.kind == "bos" && e.direction == "up"),
            "expected a BOS up: {events:?}"
        );
        let last = events.last().expect("event");
        assert_eq!(last.kind, "choch", "final break against uptrend: {events:?}");
        assert_eq!(last.direction, "down");
        // SMC analysis follows the latest event.
        let a = analyse_bars("EURUSD", AnalysisMethod::Smc, &bars, 3, None);
        assert_eq!(a.bias, "sell");
        assert!(a.bias_reason.contains(&format_bar_time(last.break_time)));
        assert!(a.objects.iter().any(|o| o.kind == "choch"));
    }

    #[test]
    fn trendline_needs_two_trend_swings() {
        // Contracting range: lower highs but higher lows, and the last
        // higher low is never broken - no proven trend, no trendline.
        let bars = anchor_series(
            &[
                (0, 1.1000),
                (10, 1.1100),
                (20, 1.1020),
                (30, 1.1080),
                (40, 1.1040),
                (50, 1.1060),
                (60, 1.1065),
            ],
            64,
        );
        let a = analyse_bars("EURUSD", AnalysisMethod::PriceAction, &bars, 3, None);
        assert_eq!(a.bias, "none", "range bias: {}", a.bias_reason);
        assert!(
            a.objects.iter().all(|o| o.kind != "trendline"),
            "no trendline without two trend swings: {:?}",
            a.objects
        );
        assert!(a.trade.is_none());
    }

    #[test]
    fn reasons_cite_bar_times_and_short_reasons_fit() {
        let bars = anchor_series(
            &[
                (0, 1.2900),
                (15, 1.3050),
                (30, 1.2920),
                (45, 1.3000),
                (60, 1.2880),
                (75, 1.2950),
                (90, 1.2840),
            ],
            95,
        );
        for method in [AnalysisMethod::PriceAction, AnalysisMethod::Smc] {
            let a = analyse_bars("GBPUSD", method, &bars, 3, None);
            assert!(!a.objects.is_empty(), "{method:?} objects");
            for o in &a.objects {
                assert!(!o.reason.is_empty(), "empty reason: {o:?}");
                assert!(
                    o.bar_times
                        .iter()
                        .any(|t| o.reason.contains(&format_bar_time(*t))),
                    "reason must cite one of its bar times: {o:?}"
                );
                assert!(
                    o.short_reason.chars().count() <= 90,
                    "legend reason too long: {o:?}"
                );
            }
            assert!(!a.bias_reason.is_empty());
            assert!(
                bars.iter().any(|b| a.bias_reason.contains(&format_bar_time(b.time))),
                "bias_reason must cite a bar: {}",
                a.bias_reason
            );
        }
    }

    #[test]
    fn method_parsing() {
        assert_eq!(
            AnalysisMethod::parse("price_action").expect("pa"),
            AnalysisMethod::PriceAction
        );
        assert_eq!(AnalysisMethod::parse("SMC").expect("smc"), AnalysisMethod::Smc);
        assert_eq!(
            AnalysisMethod::parse("smc-lite").expect("lite"),
            AnalysisMethod::SmcLite
        );
        assert!(AnalysisMethod::parse("magic").is_err());
        let _ = detect_hark;
    }
}
