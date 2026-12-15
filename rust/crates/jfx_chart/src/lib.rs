#![forbid(unsafe_code)]
//! Pure-Rust annotated candlestick chart renderer: PNG bytes for any agent.
//!
//! `render(spec, bars)` draws a dark-theme candlestick chart (green/red
//! candles, UTC time axis, price axis) with trendlines, hlines, zones,
//! markers and trade entry/SL/TP annotations. `auto: true` detects fractal
//! swing highs/lows (HH/HL/LH/LL), the latest break of structure (BOS) and
//! a trendline through the last 2-3 lower highs / higher lows; the detected
//! structure is returned alongside the PNG bytes.
//!
//! The default style (`"style": "hark"`) is a port of
//! `migration/charts/reference/hark_chart.py`: only the last 110 bars are
//! shown, fractal lookback 3, `LH1..3`/`HL1..3` labels only, a lavender
//! trendline, an orange dashed BOS segment, a supply/demand zone and trade
//! boxes over the last stretch. `"style": "classic"` keeps the previous
//! renderer unchanged.
//!
//! No system fonts and no native libraries: glyphs are an embedded bitmap
//! font (`font_data`, extracted offline from DejaVu Sans Mono) rasterised
//! into a 2x supersampled RGB buffer, downsampled and PNG-encoded in pure
//! Rust (`flate2`).

mod analysis;
mod font_data;
mod render;

pub use analysis::{
    analyse_bars, analyse_spec, classify_breaks, find_fvgs, format_bar_time, pick_order_block,
    Analysis, AnalysisMethod, AnalysedObject, ExplainedTrade, Fvg, OrderBlockPick,
    StructureEvent,
};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Maximum bars accepted by validation (mirrors the HTTP route cap).
pub const MAX_BARS: usize = 1000;
/// Maximum annotations accepted by validation.
pub const MAX_ANNOTATIONS: usize = 100;
/// Default fractal lookback for swing detection (non-H1 timeframes).
pub const DEFAULT_LOOKBACK: usize = 3;
/// Default fractal lookback on H1 (`auto: true` with no explicit lookback):
/// larger than the legacy 3 so intraday noise is not tagged as swings.
pub const DEFAULT_LOOKBACK_H1: usize = 5;

/// Default fractal lookback for a timeframe (`H1`/`1H`/`60` → 5, else 3).
#[must_use]
pub fn default_lookback_for_timeframe(timeframe: &str) -> usize {
    match timeframe.trim().to_ascii_uppercase().as_str() {
        "H1" | "1H" | "60" | "60M" => DEFAULT_LOOKBACK_H1,
        _ => DEFAULT_LOOKBACK,
    }
}

/// Symbol-aware price decimals: 3 for JPY pairs, 2 for XAU/XAG, indices and
/// crypto quoted >= 100, 5 for FX majors (incl. sub-1.0 USDCHF-style), else
/// 5 at/above 1.0 and 6 below it.
#[must_use]
pub fn price_decimals(symbol: &str, price: f64) -> usize {
    let s = symbol.trim().to_ascii_uppercase();
    if s.contains("JPY") {
        return 3;
    }
    if s.contains("XAU") || s.contains("XAG") || s.contains("BTC") || s.contains("ETH") {
        return 2;
    }
    if is_index_symbol(&s) {
        return 2;
    }
    if price.abs() >= 100.0 {
        return 2;
    }
    let fx_like = ["EUR", "GBP", "AUD", "NZD", "USD", "CHF", "CAD"]
        .iter()
        .any(|t| s.contains(t));
    if fx_like {
        return 5;
    }
    if price.abs() >= 1.0 {
        5
    } else {
        6
    }
}

fn is_index_symbol(s: &str) -> bool {
    const TOKENS: &[&str] = &[
        "NAS", "USTEC", "US30", "US500", "SPX", "DJI", "NDX", "GER40", "UK100", "JP225",
        "FRA40", "EU50", "USTECH", "TA35",
    ];
    TOKENS.iter().any(|t| s.contains(t))
}

/// Format a price with [`price_decimals`] (ASCII only, no stray characters).
#[must_use]
pub fn fmt_price(symbol: &str, price: f64) -> String {
    format!("{:.*}", price_decimals(symbol, price), price)
}

/// Pip size for pips labelling: JPY 0.01, XAU/XAG 0.1, indices/crypto and
/// other >=100 quotes 1.0, FX 0.0001.
#[must_use]
pub fn pip_size(symbol: &str, reference_price: f64) -> f64 {
    let s = symbol.trim().to_ascii_uppercase();
    if s.contains("JPY") {
        0.01
    } else if s.contains("XAU") || s.contains("XAG") {
        0.1
    } else if is_index_symbol(&s)
        || s.contains("BTC")
        || s.contains("ETH")
        || reference_price.abs() >= 100.0
    {
        1.0
    } else {
        0.0001
    }
}

/// Distance in pips between two prices for a symbol.
#[must_use]
pub fn pips_between(symbol: &str, a: f64, b: f64) -> f64 {
    let pip = pip_size(symbol, a);
    if pip <= 0.0 || !pip.is_finite() {
        0.0
    } else {
        (a - b).abs() / pip
    }
}

/// `Entry …`, `SL … (… pips)`, `TP … (… pips) 1:X.XXR` label texts.
#[must_use]
pub fn trade_label_texts(
    symbol: &str,
    entry: f64,
    stop_loss: f64,
    take_profit: f64,
    prefix: Option<&str>,
) -> (String, String, String) {
    let risk_pips = pips_between(symbol, entry, stop_loss);
    let reward_pips = pips_between(symbol, entry, take_profit);
    let rr = reward_risk(entry, stop_loss, take_profit);
    let pfx = prefix.map(|p| format!("{} ", p.trim())).unwrap_or_default();
    (
        format!("{pfx}Entry {}", fmt_price(symbol, entry)),
        format!(
            "SL {} ({risk_pips:.1} pips)",
            fmt_price(symbol, stop_loss)
        ),
        format!(
            "TP {} ({reward_pips:.1} pips)  1:{rr:.2}R",
            fmt_price(symbol, take_profit)
        ),
    )
}

/// Renderer style: `"target"` (default, proportional-font SMC chart),
/// `"hark"` (port of `migration/charts/reference/hark_chart.py`) or
/// `"classic"` (previous renderer, kept unchanged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartStyle {
    /// Target look: proportional font, left price axis, right margin for
    /// projected trendline/levels, SMC analysis overlays.
    #[default]
    Target,
    /// Hark style: last 110 bars, lookback 3, LH/HL1..3 trendline,
    /// BOS segment, supply/demand zone and trade boxes as in the reference.
    Hark,
    /// Previous renderer (all bars, timeframe lookback, classic overlays).
    Classic,
}

impl ChartStyle {
    /// Parse `"target" | "hark" | "classic"` (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "target" => Ok(Self::Target),
            "hark" => Ok(Self::Hark),
            "classic" => Ok(Self::Classic),
            other => Err(ChartError::InvalidSpec(format!(
                "style must be \"target\"|\"hark\"|\"classic\", got '{other}'"
            ))),
        }
    }

    /// Wire value (`"target"` / `"hark"` / `"classic"`).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Hark => "hark",
            Self::Classic => "classic",
        }
    }
}

/// Hark trade labels: same texts as [`trade_label_texts`] but pip counts are
/// integers and R:R has one decimal, exactly as the reference script prints
/// (`SL 1.07970 (22 pips)`, `TP 1.07310 (44 pips)  1:2.0R`).
#[must_use]
pub fn trade_label_texts_hark(
    symbol: &str,
    entry: f64,
    stop_loss: f64,
    take_profit: f64,
    prefix: Option<&str>,
) -> (String, String, String) {
    let risk_pips = pips_between(symbol, entry, stop_loss).round();
    let reward_pips = pips_between(symbol, entry, take_profit).round();
    let rr = reward_risk(entry, stop_loss, take_profit);
    let pfx = prefix.map(|p| format!("{} ", p.trim())).unwrap_or_default();
    (
        format!("{pfx}Entry {}", fmt_price(symbol, entry)),
        format!(
            "SL {} ({risk_pips:.0} pips)",
            fmt_price(symbol, stop_loss)
        ),
        format!(
            "TP {} ({reward_pips:.0} pips)  1:{rr:.1}R",
            fmt_price(symbol, take_profit)
        ),
    )
}

/// Which fractal swings get a text tag: `key` (default), `all`, or `none`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwingLabels {
    /// Only the swings that matter (last 3 trend swings + the broken swing).
    #[default]
    Key,
    /// Every detected swing.
    All,
    /// No swing tags.
    None,
}

impl SwingLabels {
    /// Parse `"key" | "all" | "none"` (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "key" => Ok(Self::Key),
            "all" => Ok(Self::All),
            "none" => Ok(Self::None),
            other => Err(ChartError::InvalidSpec(format!(
                "swingLabels must be \"key\"|\"all\"|\"none\", got '{other}'"
            ))),
        }
    }

    /// Wire value (`"key"` / `"all"` / `"none"`).
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::All => "all",
            Self::None => "none",
        }
    }
}

/// Axis-aligned label rectangle (final pixels) used by the stacking layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LabelRect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl LabelRect {
    /// Right edge.
    #[must_use]
    pub fn x1(&self) -> f64 {
        self.x + self.w
    }

    /// Bottom edge.
    #[must_use]
    pub fn y1(&self) -> f64 {
        self.y + self.h
    }

    /// True when the rects overlap (expanded by `gap`) on both axes.
    #[must_use]
    pub fn overlaps(&self, other: &Self, gap: f64) -> bool {
        self.x < other.x1() + gap
            && other.x < self.x1() + gap
            && self.y < other.y1() + gap
            && other.y < self.y1() + gap
    }
}

/// De-overlap label rects by moving them only vertically (x is preserved):
/// sorted top-to-bottom, each rect is pushed below any rect it would hit,
/// then pulled back up if that overflows `y_max`. Rects end inside
/// `[y_min, y_max]` (when they fit) and pairwise non-overlapping (with
/// `min_gap`) among rects whose x ranges overlap.
pub fn stack_label_rects(rects: &mut [LabelRect], y_min: f64, y_max: f64, min_gap: f64) {
    let gap = min_gap.max(0.0);
    let mut order: Vec<usize> = (0..rects.len()).collect();
    order.sort_by(|&a, &b| {
        rects[a]
            .y
            .partial_cmp(&rects[b].y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| rects[a].x.partial_cmp(&rects[b].x).unwrap_or(std::cmp::Ordering::Equal))
    });
    let clamp_y = |r: &LabelRect| -> f64 {
        let hi = (y_max - r.h).max(y_min);
        r.y.clamp(y_min, hi)
    };
    for &i in &order {
        rects[i].y = clamp_y(&rects[i]);
    }
    // Forward pass: push down past blockers.
    let mut placed: Vec<usize> = Vec::new();
    for &i in &order {
        for _ in 0..rects.len().max(1) {
            let blocker = placed
                .iter()
                .copied()
                .find(|&j| rects[i].overlaps(&rects[j], gap));
            match blocker {
                Some(j) => rects[i].y = rects[j].y1() + gap,
                None => break,
            }
        }
        placed.push(i);
    }
    // Backward pass if the column overflows the bottom.
    if order
        .iter()
        .any(|&i| rects[i].y1() > y_max + f64::EPSILON)
    {
        let mut above: Vec<usize> = Vec::new();
        for &i in order.iter().rev() {
            rects[i].y = clamp_y(&rects[i]);
            for _ in 0..rects.len().max(1) {
                let blocker = above
                    .iter()
                    .copied()
                    .find(|&j| rects[i].overlaps(&rects[j], gap));
                match blocker {
                    Some(j) => rects[i].y = rects[j].y - rects[i].h - gap,
                    None => break,
                }
            }
            rects[i].y = clamp_y(&rects[i]);
            above.push(i);
        }
        // Final forward sweep from the top anchor (handles clamping fallout).
        let mut placed: Vec<usize> = Vec::new();
        for &i in &order {
            rects[i].y = clamp_y(&rects[i]);
            for _ in 0..rects.len().max(1) {
                let blocker = placed
                    .iter()
                    .copied()
                    .find(|&j| rects[i].overlaps(&rects[j], gap));
                match blocker {
                    Some(j) => rects[i].y = rects[j].y1() + gap,
                    None => break,
                }
            }
            if rects[i].y1() > y_max {
                rects[i].y = (y_max - rects[i].h).max(y_min);
            }
            placed.push(i);
        }
    }
}
/// One label as drawn on the canvas (final pixels), for layout assertions.
#[derive(Debug, Clone, PartialEq)]
pub struct PlottedLabel {
    /// Label text (`Entry …`, `BOS …`, `LH1`, `Supply`, …).
    pub text: String,
    /// Rectangle the label occupies.
    pub rect: LabelRect,
    /// Label kind: `trade_chip`, `hline_chip`, `bos`, `supply`, `demand`,
    /// `swing`, `trend`, `marker`.
    pub kind: String,
}

/// Hark label layout: every plotted label, the price-axis label area and
/// the plot rectangle, in final pixels (before the PNG is encoded).
#[derive(Debug, Clone, PartialEq)]
pub struct HarkLabelLayout {
    /// All labels the hark renderer draws (trade chips included).
    pub labels: Vec<PlottedLabel>,
    /// Union area of the price tick numbers (must stay free of labels).
    pub axis_label_rect: LabelRect,
    /// Plot rectangle (labels/chips must lie fully inside it).
    pub plot_rect: LabelRect,
    /// Order-block / supply-demand box for target charts, when drawn.
    pub zone_rect: Option<LabelRect>,
}

/// Pick a collision-free position for one label near its anchor.
///
/// Candidates are generated around `desired` (above/below the anchor line,
/// left of the anchor/line end, clear of each obstacle, and stepped
/// vertically by label height + gap), clamped into `bounds`, and tried in
/// order of increasing distance from `desired`. The first candidate that
/// does not intersect any obstacle (expanded by `gap`) wins, so a label
/// only moves as far as the collision forces it to. If every candidate
/// collides, the least-colliding closest candidate is returned.
pub fn resolve_label_rect(
    desired: &LabelRect,
    anchor: (f64, f64),
    obstacles: &[LabelRect],
    bounds: LabelRect,
    gap: f64,
) -> LabelRect {
    let gap = gap.max(0.0);
    let clamp_into = |mut r: LabelRect| -> LabelRect {
        let max_x = (bounds.x1() - r.w).max(bounds.x);
        r.x = r.x.clamp(bounds.x, max_x);
        let max_y = (bounds.y1() - r.h).max(bounds.y);
        r.y = r.y.clamp(bounds.y, max_y);
        r
    };
    let edge = gap.max(4.0);
    let mut xs: Vec<f64> = vec![
        desired.x,
        anchor.0 - desired.w - edge,
        anchor.0 + edge,
        desired.x - desired.w - edge * 2.0,
    ];
    for obs in obstacles {
        xs.push(obs.x - desired.w - edge);
        xs.push(obs.x1() + edge);
        xs.push(obs.x);
        xs.push(obs.x1() - desired.w);
    }
    let step = desired.h + edge;
    let mut ys: Vec<f64> = vec![
        desired.y,
        anchor.1 - desired.h / 2.0,
        anchor.1 - desired.h - edge,
        anchor.1 + edge,
    ];
    for k in 1..=4 {
        ys.push(desired.y - step * k as f64);
        ys.push(desired.y + step * k as f64);
    }
    for obs in obstacles {
        ys.push(obs.y - desired.h - gap);
        ys.push(obs.y1() + gap);
    }
    let mut candidates: Vec<LabelRect> = Vec::new();
    for &x in &xs {
        for &y in &ys {
            let cand = clamp_into(LabelRect {
                x,
                y,
                w: desired.w,
                h: desired.h,
            });
            if !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }
    }
    // Prefer nudging vertically (above/below the anchor line, keeping the
    // label's x at its line end) over shifting horizontally along it:
    // horizontal moves are weighted 1.5x so an above/below placement wins
    // unless it is much further away.
    let dist = |c: &LabelRect| (c.x - desired.x).abs() * 1.5 + (c.y - desired.y).abs();
    candidates.sort_by(|a, b| {
        dist(a)
            .partial_cmp(&dist(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for cand in &candidates {
        if !obstacles.iter().any(|o| cand.overlaps(o, gap)) {
            return *cand;
        }
    }
    candidates
        .iter()
        .min_by_key(|c| {
            let hits = obstacles.iter().filter(|o| c.overlaps(o, gap)).count();
            (hits, (dist(c) * 1000.0) as i64)
        })
        .copied()
        .unwrap_or_else(|| clamp_into(*desired))
}

/// Default output width (final pixels).
pub const DEFAULT_WIDTH: u32 = 1200;
/// Default output height (final pixels).
pub const DEFAULT_HEIGHT: u32 = 800;

/// Chart rendering / validation failures. `code()` is the stable wire code.
#[derive(Debug, thiserror::Error)]
pub enum ChartError {
    /// No bars supplied.
    #[error("no bars supplied")]
    EmptyBars,
    /// More than [`MAX_BARS`] bars.
    #[error("too many bars: {0} (max {MAX_BARS})")]
    TooManyBars(usize),
    /// More than [`MAX_ANNOTATIONS`] annotations.
    #[error("too many annotations: {0} (max {MAX_ANNOTATIONS})")]
    TooManyAnnotations(usize),
    /// A numeric field was NaN/Infinity (or not a number).
    #[error("non-finite or missing number: {0}")]
    NonFinite(&'static str),
    /// Structurally invalid annotation/spec (bad type, equal points, …).
    #[error("invalid chart spec: {0}")]
    InvalidSpec(String),
    /// Encoding failure.
    #[error("chart render failed: {0}")]
    Render(String),
}

impl ChartError {
    /// Stable machine-readable error code for API responses.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyBars => "empty_bars",
            Self::TooManyBars(_) => "too_many_bars",
            Self::TooManyAnnotations(_) => "too_many_annotations",
            Self::NonFinite(_) => "non_finite_number",
            Self::InvalidSpec(_) => "invalid_spec",
            Self::Render(_) => "render_failed",
        }
    }
}

/// Result alias.
pub type Result<T> = std::result::Result<T, ChartError>;

/// One OHLC bar. `time` is unix seconds (UTC); millisecond inputs are
/// normalised by [`Bar::from_json_value`].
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
    /// Parse `{time, open, high, low, close}` from JSON. `time` may be
    /// seconds, milliseconds (> 1e11), a numeric string, or ISO-8601.
    pub fn from_json_value(value: &Value) -> Result<Self> {
        let field = |keys: &[&str]| keys.iter().find_map(|k| value.get(*k));
        let num = |keys: &[&str], name: &'static str| -> Result<f64> {
            let v = field(keys)
                .and_then(Value::as_f64)
                .filter(|f| f.is_finite())
                .ok_or(ChartError::NonFinite(name))?;
            Ok(v)
        };
        let time = parse_time_value(field(&["time", "timestamp", "t", "ts", "openTime"]))
            .ok_or(ChartError::NonFinite("bar.time"))?;
        Ok(Self {
            time,
            open: num(&["open", "o"], "bar.open")?,
            high: num(&["high", "h"], "bar.high")?,
            low: num(&["low", "l"], "bar.low")?,
            close: num(&["close", "c"], "bar.close")?,
        })
    }
}

/// Parse a JSON time value (seconds / milliseconds / numeric string /
/// RFC3339) into unix seconds.
#[must_use]
pub fn parse_time_value(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => {
            let f = n.as_f64().filter(|v| v.is_finite())?;
            Some(normalise_epoch(f))
        }
        Value::String(s) => {
            let s = s.trim();
            if let Ok(f) = s.parse::<f64>() {
                if f.is_finite() {
                    return Some(normalise_epoch(f));
                }
            }
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|dt| dt.timestamp())
        }
        _ => None,
    }
}

fn normalise_epoch(v: f64) -> i64 {
    // Seconds are ~1.7e9 today; milliseconds ~1.7e12. 1e11 cleanly splits.
    if v.abs() > 100_000_000_000.0 {
        (v / 1000.0) as i64
    } else {
        v as i64
    }
}

/// A point in (time, price) space for trendlines / markers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartPoint {
    /// Unix seconds (UTC).
    pub time: i64,
    /// Price.
    pub price: f64,
}

impl ChartPoint {
    fn from_json_value(value: &Value) -> Result<Self> {
        if let Some(pair) = value.as_array() {
            if pair.len() == 2 {
                let time = parse_time_value(pair.first())
                    .ok_or(ChartError::NonFinite("point.time"))?;
                let price = pair
                    .get(1)
                    .and_then(Value::as_f64)
                    .filter(|f| f.is_finite())
                    .ok_or(ChartError::NonFinite("point.price"))?;
                return Ok(Self { time, price });
            }
        }
        let time = parse_time_value(
            value
                .get("time")
                .or_else(|| value.get("timestamp"))
                .or_else(|| value.get("t")),
        )
        .ok_or(ChartError::NonFinite("point.time"))?;
        let price = value
            .get("price")
            .or_else(|| value.get("p"))
            .or_else(|| value.get("value"))
            .and_then(Value::as_f64)
            .filter(|f| f.is_finite())
            .ok_or(ChartError::NonFinite("point.price"))?;
        Ok(Self { time, price })
    }
}

/// Hline dash pattern.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineStyle {
    /// Continuous line.
    Solid,
    /// Dashed line.
    Dashed,
    /// Dotted line.
    Dotted,
}

impl LineStyle {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dashed" | "dash" => Self::Dashed,
            "dotted" | "dot" => Self::Dotted,
            _ => Self::Solid,
        }
    }
}

/// One drawing instruction overlaid on the candles.
#[derive(Debug, Clone, PartialEq)]
pub enum Annotation {
    /// Straight line through two points; `extend` projects it to the right
    /// plot edge.
    Trendline {
        /// Segment endpoints.
        points: [ChartPoint; 2],
        /// Extend beyond the second point to the right edge.
        extend: bool,
        /// Optional colour (name or `#RRGGBB`).
        color: Option<String>,
        /// Optional label drawn near the right end.
        label: Option<String>,
    },
    /// Horizontal price line.
    Hline {
        /// Price level.
        price: f64,
        /// Optional label (rendered in a chip, never clipped).
        label: Option<String>,
        /// Optional colour.
        color: Option<String>,
        /// Dash pattern.
        style: LineStyle,
    },
    /// Shaded price zone, optionally bounded in time.
    Zone {
        /// One zone edge (price).
        from_price: f64,
        /// Other zone edge (price).
        to_price: f64,
        /// Optional start time (default: first bar).
        from_time: Option<i64>,
        /// Optional end time (default: last bar).
        to_time: Option<i64>,
        /// Optional label.
        label: Option<String>,
        /// Optional colour.
        color: Option<String>,
        /// Fill opacity 0..1 (clamped).
        opacity: f64,
    },
    /// Dated text marker (e.g. `LH`, `BOS`) at a price.
    Marker {
        /// Marker time (unix seconds).
        time: i64,
        /// Marker price.
        price: f64,
        /// Marker text.
        text: String,
        /// Optional colour.
        color: Option<String>,
    },
    /// Trade plan: entry / stop-loss / take-profit lines with R:R label.
    Trade {
        /// `buy` or `sell` (aliases `long`/`short` accepted).
        side: String,
        /// Entry price.
        entry: f64,
        /// Stop-loss price.
        stop_loss: f64,
        /// Take-profit price.
        take_profit: f64,
        /// Optional start time for the lines (default: first bar).
        time: Option<i64>,
        /// Optional extra label prefix.
        label: Option<String>,
    },
}

fn json_num(value: &Value, keys: &[&str], name: &'static str) -> Result<f64> {
    keys.iter()
        .find_map(|k| value.get(*k))
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .ok_or(ChartError::NonFinite(name))
}

fn json_opt_str(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| value.get(*k))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn json_opt_time(value: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|k| value.get(*k))
        .and_then(|v| parse_time_value(Some(v)))
}

impl Annotation {
    /// Parse one annotation object: `{"type": "hline", ...}` (field aliases
    /// such as `stopLoss`/`sl`, `takeProfit`/`tp`, `fromPrice` are accepted).
    pub fn from_json_value(value: &Value) -> Result<Self> {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .ok_or_else(|| ChartError::InvalidSpec("annotation.type is required".into()))?;
        match kind.as_str() {
            "trendline" | "trend_line" | "line" => {
                let points_value = value.get("points").cloned();
                let p1 = value
                    .get("p1")
                    .or_else(|| value.get("start"))
                    .or_else(|| value.get("from"))
                    .or_else(|| value.get("a"));
                let p2 = value
                    .get("p2")
                    .or_else(|| value.get("end"))
                    .or_else(|| value.get("to"))
                    .or_else(|| value.get("b"));
                let points = if let Some(arr) = points_value.as_ref().and_then(Value::as_array) {
                    if arr.len() != 2 {
                        return Err(ChartError::InvalidSpec(
                            "trendline.points must have exactly 2 points".into(),
                        ));
                    }
                    [
                        ChartPoint::from_json_value(&arr[0])?,
                        ChartPoint::from_json_value(&arr[1])?,
                    ]
                } else if let (Some(a), Some(b)) = (p1, p2) {
                    [
                        ChartPoint::from_json_value(a)?,
                        ChartPoint::from_json_value(b)?,
                    ]
                } else {
                    return Err(ChartError::InvalidSpec(
                        "trendline needs points:[p1,p2] or p1/p2".into(),
                    ));
                };
                if points[0].time == points[1].time {
                    return Err(ChartError::InvalidSpec(
                        "trendline points must have distinct times".into(),
                    ));
                }
                Ok(Self::Trendline {
                    points,
                    extend: value
                        .get("extend")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    color: json_opt_str(value, &["color", "colour"]),
                    label: json_opt_str(value, &["label", "text"]),
                })
            }
            "hline" | "horizontal" | "horizontal_line" | "level" => Ok(Self::Hline {
                price: json_num(value, &["price", "value", "level"], "hline.price")?,
                label: json_opt_str(value, &["label", "text"]),
                color: json_opt_str(value, &["color", "colour"]),
                style: value
                    .get("style")
                    .and_then(Value::as_str)
                    .map(LineStyle::parse)
                    .unwrap_or(LineStyle::Solid),
            }),
            "zone" | "range" | "box" => {
                let from_price = json_num(
                    value,
                    &["fromPrice", "priceFrom", "from_price", "top", "from"],
                    "zone.fromPrice",
                )?;
                let to_price = json_num(
                    value,
                    &["toPrice", "priceTo", "to_price", "bottom", "to"],
                    "zone.toPrice",
                )?;
                if from_price == to_price {
                    return Err(ChartError::InvalidSpec(
                        "zone from/to prices must differ".into(),
                    ));
                }
                Ok(Self::Zone {
                    from_price,
                    to_price,
                    from_time: json_opt_time(
                        value,
                        &["fromTime", "from_time", "startTime", "start_time"],
                    ),
                    to_time: json_opt_time(
                        value,
                        &["toTime", "to_time", "endTime", "end_time"],
                    ),
                    label: json_opt_str(value, &["label", "text"]),
                    color: json_opt_str(value, &["color", "colour"]),
                    opacity: value
                        .get("opacity")
                        .and_then(Value::as_f64)
                        .filter(|f| f.is_finite())
                        .unwrap_or(0.18)
                        .clamp(0.0, 1.0),
                })
            }
            "marker" | "label" | "point" => {
                let text = json_opt_str(value, &["text", "label"])
                    .ok_or_else(|| ChartError::InvalidSpec("marker.text is required".into()))?;
                Ok(Self::Marker {
                    time: json_opt_time(value, &["time", "timestamp", "t"])
                        .ok_or(ChartError::NonFinite("marker.time"))?,
                    price: json_num(value, &["price", "p", "value"], "marker.price")?,
                    text,
                    color: json_opt_str(value, &["color", "colour"]),
                })
            }
            "trade" | "position" | "order" => {
                let side_raw = json_opt_str(value, &["side"])
                    .ok_or_else(|| ChartError::InvalidSpec("trade.side is required".into()))?;
                let side = match side_raw.to_ascii_lowercase().as_str() {
                    "buy" | "long" | "b" => "buy".to_string(),
                    "sell" | "short" | "s" => "sell".to_string(),
                    other => {
                        return Err(ChartError::InvalidSpec(format!(
                            "trade.side must be buy|sell, got '{other}'"
                        )));
                    }
                };
                let entry = json_num(
                    value,
                    &["entry", "entryPrice", "entry_price", "price"],
                    "trade.entry",
                )?;
                let stop_loss = json_num(
                    value,
                    &["stopLoss", "stop_loss", "stop_loss_price", "sl"],
                    "trade.stopLoss",
                )?;
                let take_profit = json_num(
                    value,
                    &["takeProfit", "take_profit", "take_profit_price", "tp"],
                    "trade.takeProfit",
                )?;
                if stop_loss == entry {
                    return Err(ChartError::InvalidSpec(
                        "trade.stopLoss must differ from entry".into(),
                    ));
                }
                Ok(Self::Trade {
                    side,
                    entry,
                    stop_loss,
                    take_profit,
                    time: json_opt_time(value, &["time", "timestamp", "startTime", "fromTime"]),
                    label: json_opt_str(value, &["label"]),
                })
            }
            other => Err(ChartError::InvalidSpec(format!(
                "unknown annotation type '{other}'"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for Annotation {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Self::from_json_value(&value).map_err(serde::de::Error::custom)
    }
}

impl Serialize for Annotation {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let value = match self {
            Self::Trendline {
                points,
                extend,
                color,
                label,
            } => serde_json::json!({
                "type": "trendline",
                "points": points,
                "extend": extend,
                "color": color,
                "label": label,
            }),
            Self::Hline {
                price,
                label,
                color,
                style,
            } => serde_json::json!({
                "type": "hline",
                "price": price,
                "label": label,
                "color": color,
                "style": match style {
                    LineStyle::Solid => "solid",
                    LineStyle::Dashed => "dashed",
                    LineStyle::Dotted => "dotted",
                },
            }),
            Self::Zone {
                from_price,
                to_price,
                from_time,
                to_time,
                label,
                color,
                opacity,
            } => serde_json::json!({
                "type": "zone",
                "fromPrice": from_price,
                "toPrice": to_price,
                "fromTime": from_time,
                "toTime": to_time,
                "label": label,
                "color": color,
                "opacity": opacity,
            }),
            Self::Marker {
                time,
                price,
                text,
                color,
            } => serde_json::json!({
                "type": "marker",
                "time": time,
                "price": price,
                "text": text,
                "color": color,
            }),
            Self::Trade {
                side,
                entry,
                stop_loss,
                take_profit,
                time,
                label,
            } => serde_json::json!({
                "type": "trade",
                "side": side,
                "entry": entry,
                "stopLoss": stop_loss,
                "takeProfit": take_profit,
                "time": time,
                "label": label,
            }),
        };
        value.serialize(serializer)
    }
}

/// `auto` option: `true`, or `{"lookback": 5}` (a.k.a. `swingLookback`).
/// `On { lookback: 0 }` means "use the timeframe default" (`5` on H1, else 3);
/// `ChartSpec::effective_lookback` resolves it against the spec timeframe.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum AutoSpec {
    /// Disabled.
    #[default]
    Off,
    /// Enabled with a fractal lookback (bars each side); 0 = timeframe default.
    On {
        /// Fractal lookback (0 = timeframe default).
        lookback: usize,
    },
}

impl AutoSpec {
    /// Enabled?
    #[must_use]
    pub fn enabled(&self) -> bool {
        matches!(self, Self::On { .. })
    }

    /// Fractal lookback in use (timeframe-agnostic: 0 resolves to the H1
    /// default, 5; use `ChartSpec::effective_lookback` for the exact value).
    #[must_use]
    pub fn lookback(&self) -> usize {
        match self {
            Self::Off => DEFAULT_LOOKBACK,
            Self::On { lookback: 0 } => DEFAULT_LOOKBACK_H1,
            Self::On { lookback } => (*lookback).clamp(1, 10),
        }
    }

    fn from_value(value: Option<&Value>) -> Self {
        Self::from_value_with_default(value, DEFAULT_LOOKBACK)
    }

    fn from_value_with_default(value: Option<&Value>, _default_lookback: usize) -> Self {
        // No explicit lookback -> 0 sentinel, resolved against the timeframe
        // by `ChartSpec::effective_lookback` (5 on H1, else 3).
        match value {
            Some(Value::Bool(true)) => Self::On { lookback: 0 },
            Some(Value::Object(map)) => {
                let lookback = map
                    .get("lookback")
                    .or_else(|| map.get("swingLookback"))
                    .or_else(|| map.get("swing_lookback"))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize);
                Self::On {
                    lookback: lookback.map_or(0, |n| {
                        if n == 0 {
                            0
                        } else {
                            n.clamp(1, 10)
                        }
                    }),
                }
            }
            _ => Self::Off,
        }
    }
}

impl Serialize for AutoSpec {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Off => serializer.serialize_bool(false),
            Self::On { .. } => {
                serde_json::json!({ "lookback": self.lookback() }).serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for AutoSpec {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(Self::from_value(Some(&value)))
    }
}

/// Full chart request (everything except the bars themselves).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSpec {
    /// Symbol label (e.g. `GBPUSD`); also drives price formatting (`JPY`).
    #[serde(default)]
    pub symbol: String,
    /// Timeframe label (e.g. `H1`); drives time-axis formatting.
    #[serde(default = "default_timeframe")]
    pub timeframe: String,
    /// Optional custom title (prefix of the generated title).
    #[serde(default)]
    pub title: Option<String>,
    /// Output width in pixels.
    #[serde(default)]
    pub width: Option<u32>,
    /// Output height in pixels.
    #[serde(default)]
    pub height: Option<u32>,
    /// Price axis side: `true` = right (default), `false` = left.
    #[serde(default = "default_true")]
    pub price_axis_right: bool,
    /// Renderer style (`"target"` default, `"hark"` and `"classic"` legacy).
    /// JSON: `"style"`.
    #[serde(default)]
    pub style: ChartStyle,
    /// Explained-analysis method: `"price_action"`, `"smc"`, or `"smc_lite"`.
    /// Absent defaults to `"smc"` for the `target` style and legacy `"smc_lite"`
    /// for `hark`/`classic`.
    /// JSON: `"method"`.
    #[serde(default)]
    pub method: AnalysisMethod,
    /// Auto structure detection.
    #[serde(default)]
    pub auto: AutoSpec,
    /// Which swings get tags: `key` (default) / `all` / `none`.
    /// JSON: `"swingLabels"` (alias `"swing_labels"`).
    #[serde(default, alias = "swing_labels")]
    pub swing_labels: SwingLabels,
    /// Draw the auto supply/demand zone when `auto` is on (default `true`).
    /// JSON: `"autoZone"` (alias `"auto_zone"`).
    #[serde(default = "default_true", alias = "auto_zone")]
    pub auto_zone: bool,
    /// Opt-in reasons legend for explained methods (`price_action` / `smc`):
    /// numbered circle badges on every analysed object plus the legend panel
    /// under the plot. **Default `false`** — the plot uses the full image
    /// height and no numbered markers are drawn; the full reasons stay in
    /// the JSON `analysis` regardless. JSON: `"legend": true`.
    #[serde(default)]
    pub legend: bool,
    /// Optional top-level fractal lookback override.
    #[serde(default, alias = "swing_lookback")]
    pub lookback: Option<usize>,
    /// Caller-supplied annotations (applied in order).
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    /// Bars may travel inside the spec for the CLI; `render` also takes
    /// them separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bars: Option<Vec<Bar>>,
}

fn default_timeframe() -> String {
    "H1".to_string()
}

fn default_true() -> bool {
    true
}

impl Default for ChartSpec {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            timeframe: default_timeframe(),
            title: None,
            width: None,
            height: None,
            price_axis_right: true,
            style: ChartStyle::Target,
            method: AnalysisMethod::Smc,
            auto: AutoSpec::Off,
            swing_labels: SwingLabels::Key,
            auto_zone: true,
            legend: false,
            lookback: None,
            annotations: Vec::new(),
            bars: None,
        }
    }
}

impl ChartSpec {
    /// Parse a spec object (the HTTP body / CLI `--spec` file). Unknown
    /// fields are ignored; `priceAxis: "left"` and `axis: "left"` are
    /// accepted alongside `price_axis_right: false`.
    pub fn from_json_value(value: &Value) -> Result<Self> {
        let annotations = match value.get("annotations") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(Annotation::from_json_value)
                .collect::<Result<Vec<_>>>()?,
            Some(_) => {
                return Err(ChartError::InvalidSpec(
                    "annotations must be an array".into(),
                ));
            }
        };
        let axis_left = ["priceAxis", "price_axis", "axis"]
            .iter()
            .filter_map(|k| value.get(*k))
            .any(|v| {
                v.as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("left"))
            });
        let timeframe_parsed = value
            .get("timeframe")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_timeframe);
        let mut lookback = value
            .get("lookback")
            .or_else(|| value.get("swingLookback"))
            .or_else(|| value.get("swing_lookback"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let mut auto = AutoSpec::from_value_with_default(
            value.get("auto"),
            default_lookback_for_timeframe(&timeframe_parsed),
        );
        if let Some(n) = lookback {
            lookback = Some(n.clamp(1, 10));
            if auto.enabled() {
                auto = AutoSpec::On { lookback: n.clamp(1, 10) };
            }
        }
        // swingLabels / autoZone: top-level, or nested in the `auto` object.
        let auto_obj = value.get("auto").and_then(Value::as_object);
        let swing_labels_raw = value
            .get("swingLabels")
            .or_else(|| value.get("swing_labels"))
            .or_else(|| auto_obj.and_then(|m| m.get("swingLabels")))
            .or_else(|| auto_obj.and_then(|m| m.get("swing_labels")));
        let swing_labels = match swing_labels_raw {
            None => SwingLabels::Key,
            Some(v) => SwingLabels::parse(
                v.as_str()
                    .ok_or_else(|| ChartError::InvalidSpec("swingLabels must be a string".into()))?,
            )?,
        };
        let auto_zone_raw = value
            .get("autoZone")
            .or_else(|| value.get("auto_zone"))
            .or_else(|| auto_obj.and_then(|m| m.get("autoZone")))
            .or_else(|| auto_obj.and_then(|m| m.get("auto_zone")));
        let auto_zone = match auto_zone_raw {
            None => true,
            Some(v) => v.as_bool().ok_or_else(|| {
                ChartError::InvalidSpec("autoZone must be a boolean".into())
            })?,
        };
        let style = match value.get("style") {
            None | Some(Value::Null) => ChartStyle::Target,
            Some(v) => ChartStyle::parse(
                v.as_str()
                    .ok_or_else(|| ChartError::InvalidSpec("style must be a string".into()))?,
            )?,
        };
        let method = match value.get("method") {
            None | Some(Value::Null) => {
                if style == ChartStyle::Target {
                    AnalysisMethod::Smc
                } else {
                    AnalysisMethod::SmcLite
                }
            }
            Some(v) => AnalysisMethod::parse(
                v.as_str()
                    .ok_or_else(|| ChartError::InvalidSpec("method must be a string".into()))?,
            )
            .map_err(ChartError::InvalidSpec)?,
        };
        let legend = match value.get("legend") {
            None | Some(Value::Null) => false,
            Some(v) => v.as_bool().ok_or_else(|| {
                ChartError::InvalidSpec("legend must be a boolean".into())
            })?,
        };
        let bars = match value.get("bars") {
            Some(Value::Array(items)) => Some(
                items
                    .iter()
                    .map(Bar::from_json_value)
                    .collect::<Result<Vec<_>>>()?,
            ),
            _ => None,
        };
        Ok(Self {
            symbol: value
                .get("symbol")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string(),
            timeframe: timeframe_parsed,
            title: json_opt_str(value, &["title"]),
            width: value.get("width").and_then(Value::as_u64).map(|n| n as u32),
            height: value
                .get("height")
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            price_axis_right: !axis_left
                && value
                    .get("price_axis_right")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            style,
            method,
            auto,
            swing_labels,
            auto_zone,
            legend,
            lookback,
            annotations,
            bars,
        })
    }

    /// Effective fractal lookback (spec override > explicit auto lookback >
    /// style default: hark always 3, classic timeframe default 5 on H1,
    /// else 3).
    #[must_use]
    pub fn effective_lookback(&self) -> usize {
        if let Some(n) = self.lookback {
            return n.clamp(1, 10);
        }
        match self.auto {
            AutoSpec::On { lookback: 0 } | AutoSpec::Off => {
                if self.style == ChartStyle::Hark {
                    DEFAULT_LOOKBACK
                } else {
                    default_lookback_for_timeframe(&self.timeframe)
                }
            }
            AutoSpec::On { lookback } => lookback.clamp(1, 10),
        }
    }
}

/// A detected fractal swing point.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Swing {
    /// Bar time (unix seconds).
    pub time: i64,
    /// Swing extreme price (high for highs, low for lows).
    pub price: f64,
    /// `high` or `low`.
    pub kind: String,
    /// Structure label: `HH`/`LH`/`EQH` for highs, `HL`/`LL`/`EQL` for lows.
    pub label: String,
}

/// The latest break of structure.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bos {
    /// `up` (close through last swing high) or `down` (through last swing low).
    pub direction: String,
    /// Break bar time (unix seconds).
    pub time: i64,
    /// Broken level (the swing extreme that was taken out).
    pub price: f64,
    /// Time of the broken swing.
    pub swing_time: i64,
    /// Price of the broken swing (equals `price`).
    pub swing_price: f64,
}

/// Detected trend from the last 2-3 monotonic swing extremes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrendDetected {
    /// `down` (lower highs) or `up` (higher lows).
    pub direction: String,
    /// Swing points the trendline runs through (2-3).
    pub points: Vec<ChartPoint>,
}

/// Auto supply/demand zone from the last trend swing candle: in a downtrend
/// the body-to-high slice of the last lower-high candle (supply); in an
/// uptrend the body-to-low slice of the last higher-low candle (demand).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutoZone {
    /// `supply` (downtrend) or `demand` (uptrend).
    pub kind: String,
    /// Lower zone edge price.
    pub from_price: f64,
    /// Upper zone edge price.
    pub to_price: f64,
    /// Time of the candle that formed the zone (the swing bar).
    pub time: i64,
    /// Time of the matched swing (equals `time`).
    pub swing_time: i64,
    /// Price of the matched swing extreme (the zone's far edge).
    pub swing_price: f64,
}

impl AutoZone {
    /// Display label (`"Supply zone"` / `"Demand zone"`).
    #[must_use]
    pub fn label(&self) -> &'static str {
        if self.kind == "supply" {
            "Supply zone"
        } else {
            "Demand zone"
        }
    }
}

/// Everything `auto` detected (always computed; only drawn when enabled).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Detected {
    /// Fractal swings in time order.
    pub swings: Vec<Swing>,
    /// Latest break of structure, if any.
    pub bos: Option<Bos>,
    /// Trendline through the last lower highs / higher lows, if any.
    pub trend: Option<TrendDetected>,
    /// Auto supply/demand zone from the last trend swing candle, if any.
    pub auto_zone: Option<AutoZone>,
    /// Hark lower highs (`LH1`..`LH3`, chronological) when the hark
    /// structure is down; empty in classic mode without a downtrend and
    /// whenever the hark structure is up. Serialized as `lower_highs`.
    #[serde(default)]
    pub lower_highs: Vec<Swing>,
    /// Hark higher lows (`HL1`..`HL3`, chronological) when the hark
    /// structure is up; empty otherwise. Serialized as `higher_lows`.
    #[serde(default)]
    pub higher_lows: Vec<Swing>,
    /// Hark supply/demand zone (same value as `auto_zone` in hark mode).
    /// Serialized as `zone`.
    #[serde(default)]
    pub zone: Option<AutoZone>,
}

/// The swings that matter for labelling (`swingLabels: "key"`): the last 3
/// trend swings (lower highs in a downtrend, higher lows in an uptrend) plus
/// the swing broken by the latest BOS — at most 4, in time order.
#[must_use]
pub fn key_swings(detected: &Detected) -> Vec<Swing> {
    let mut picked: Vec<Swing> = Vec::new();
    let push_unique = |s: &Swing, out: &mut Vec<Swing>| {
        if !out.iter().any(|p| p.time == s.time && p.kind == s.kind) {
            out.push(s.clone());
        }
    };
    if let Some(trend) = &detected.trend {
        for point in &trend.points {
            if let Some(s) = detected
                .swings
                .iter()
                .find(|s| s.time == point.time && (s.price - point.price).abs() < 1e-12)
            {
                push_unique(s, &mut picked);
            }
        }
        // Trend points are capped at 3 by detection; belt-and-braces.
        if picked.len() > 3 {
            picked = picked[picked.len() - 3..].to_vec();
        }
    }
    if picked.is_empty() {
        // No trend: fall back to the BOS side's last 3 swings.
        let down = match (&detected.trend, &detected.bos) {
            (Some(t), _) => t.direction == "down",
            (None, Some(b)) => b.direction == "down",
            (None, None) => true,
        };
        let (kind, label) = if down { ("high", "LH") } else { ("low", "HL") };
        let mut last: Vec<&Swing> = detected
            .swings
            .iter()
            .filter(|s| s.kind == kind && s.label == label)
            .rev()
            .take(3)
            .collect();
        last.reverse();
        for s in last {
            push_unique(s, &mut picked);
        }
    }
    if let Some(bos) = &detected.bos {
        if let Some(s) = detected
            .swings
            .iter()
            .find(|s| s.time == bos.swing_time && (s.price - bos.swing_price).abs() < 1e-12)
        {
            push_unique(s, &mut picked);
        }
    }
    picked.sort_by_key(|s| s.time);
    picked
}

/// Swings to tag for a `swingLabels` mode.
#[must_use]
pub fn labelled_swings(detected: &Detected, mode: SwingLabels) -> Vec<Swing> {
    match mode {
        SwingLabels::Key => key_swings(detected),
        SwingLabels::All => detected.swings.clone(),
        SwingLabels::None => Vec::new(),
    }
}

/// Latest swing whose extreme price lies inside `[lo, hi]` (used to anchor a
/// user zone with no `fromTime` at its forming candle when `auto` is on).
#[must_use]
pub fn matched_swing_time(swings: &[Swing], lo: f64, hi: f64) -> Option<i64> {
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    swings
        .iter()
        .rev()
        .find(|s| s.price >= lo - 1e-12 && s.price <= hi + 1e-12)
        .map(|s| s.time)
}

fn detect_auto_zone(
    bars: &[Bar],
    swings: &[Swing],
    bos: &Option<Bos>,
    trend: &Option<TrendDetected>,
) -> Option<AutoZone> {
    // Anchor swing: last trend point, else last LH/HL on the BOS side.
    let (down, anchor_time, anchor_price) = if let Some(t) = trend {
        let last = t.points.last()?;
        (t.direction == "down", last.time, last.price)
    } else if let Some(b) = bos {
        let down = b.direction == "down";
        let (kind, label) = if down { ("high", "LH") } else { ("low", "HL") };
        let s = swings
            .iter()
            .rev()
            .find(|s| s.kind == kind && s.label == label)
            .or_else(|| swings.iter().rev().find(|s| s.kind == kind))?;
        (down, s.time, s.price)
    } else {
        return None;
    };
    let bar = bars.iter().find(|b| b.time == anchor_time)?;
    let body_top = bar.open.max(bar.close);
    let body_bot = bar.open.min(bar.close);
    if down {
        let mut from = body_top;
        if from >= bar.high {
            from = body_bot;
        }
        if from >= bar.high {
            from = bar.low;
        }
        if from >= bar.high {
            return None;
        }
        Some(AutoZone {
            kind: "supply".to_string(),
            from_price: from,
            to_price: bar.high,
            time: bar.time,
            swing_time: anchor_time,
            swing_price: anchor_price,
        })
    } else {
        let mut to = body_bot;
        if to <= bar.low {
            to = body_top;
        }
        if to <= bar.low {
            to = bar.high;
        }
        if to <= bar.low {
            return None;
        }
        Some(AutoZone {
            kind: "demand".to_string(),
            from_price: bar.low,
            to_price: to,
            time: bar.time,
            swing_time: anchor_time,
            swing_price: anchor_price,
        })
    }
}

/// Sort bars by time and de-duplicate (last wins) — the renderer's
/// canonical series.
#[must_use]
pub fn normalise_bars(bars: &[Bar]) -> Vec<Bar> {
    let mut sorted: Vec<Bar> = bars
        .iter()
        .filter(|b| {
            b.open.is_finite()
                && b.high.is_finite()
                && b.low.is_finite()
                && b.close.is_finite()
        })
        .cloned()
        .collect();
    sorted.sort_by_key(|b| b.time);
    sorted.dedup_by(|a, b| {
        if a.time == b.time {
            *b = a.clone();
            true
        } else {
            false
        }
    });
    sorted
}

/// Validate a spec + bars pair (the HTTP route maps these to 400s).
pub fn validate(spec: &ChartSpec, bars: &[Bar]) -> Result<()> {
    if bars.is_empty() {
        return Err(ChartError::EmptyBars);
    }
    if bars.len() > MAX_BARS {
        return Err(ChartError::TooManyBars(bars.len()));
    }
    if spec.annotations.len() > MAX_ANNOTATIONS {
        return Err(ChartError::TooManyAnnotations(spec.annotations.len()));
    }
    for bar in bars {
        if ![bar.open, bar.high, bar.low, bar.close].iter().all(|v| v.is_finite()) {
            return Err(ChartError::NonFinite("bar.ohlc"));
        }
    }
    for annotation in &spec.annotations {
        match annotation {
            Annotation::Trendline { points, .. } => {
                if points[0].time == points[1].time {
                    return Err(ChartError::InvalidSpec(
                        "trendline points must have distinct times".into(),
                    ));
                }
                if !points.iter().all(|p| p.price.is_finite()) {
                    return Err(ChartError::NonFinite("trendline.price"));
                }
            }
            Annotation::Hline { price, .. } => {
                if !price.is_finite() {
                    return Err(ChartError::NonFinite("hline.price"));
                }
            }
            Annotation::Zone {
                from_price,
                to_price,
                ..
            } => {
                if !from_price.is_finite() || !to_price.is_finite() {
                    return Err(ChartError::NonFinite("zone.price"));
                }
                if from_price == to_price {
                    return Err(ChartError::InvalidSpec(
                        "zone from/to prices must differ".into(),
                    ));
                }
            }
            Annotation::Marker { price, .. } => {
                if !price.is_finite() {
                    return Err(ChartError::NonFinite("marker.price"));
                }
            }
            Annotation::Trade {
                entry,
                stop_loss,
                take_profit,
                ..
            } => {
                if ![*entry, *stop_loss, *take_profit]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err(ChartError::NonFinite("trade.price"));
                }
                if *stop_loss == *entry {
                    return Err(ChartError::InvalidSpec(
                        "trade.stopLoss must differ from entry".into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Fractal swing detection with HH/HL/LH/LL labelling.
#[must_use]
pub fn detect_swings(bars: &[Bar], lookback: usize) -> Vec<Swing> {
    let lookback = lookback.clamp(1, 10);
    let mut swings = Vec::new();
    let mut last_high: Option<f64> = None;
    let mut last_low: Option<f64> = None;
    for i in 0..bars.len() {
        let lo = i.saturating_sub(lookback);
        let hi = (i + lookback).min(bars.len().saturating_sub(1));
        if lo == i || hi == i {
            continue; // need a full window both sides
        }
        let is_high = (lo..=hi).all(|j| j == i || bars[j].high < bars[i].high);
        let is_low = (lo..=hi).all(|j| j == i || bars[j].low > bars[i].low);
        if is_high {
            let label = match last_high {
                None => "HH",
                Some(prev) if bars[i].high > prev => "HH",
                Some(prev) if bars[i].high < prev => "LH",
                Some(_) => "EQH",
            };
            last_high = Some(bars[i].high);
            swings.push(Swing {
                time: bars[i].time,
                price: bars[i].high,
                kind: "high".to_string(),
                label: label.to_string(),
            });
        }
        if is_low {
            let label = match last_low {
                None => "LL",
                Some(prev) if bars[i].low < prev => "LL",
                Some(prev) if bars[i].low > prev => "HL",
                Some(_) => "EQL",
            };
            last_low = Some(bars[i].low);
            swings.push(Swing {
                time: bars[i].time,
                price: bars[i].low,
                kind: "low".to_string(),
                label: label.to_string(),
            });
        }
    }
    swings.sort_by_key(|s| s.time);
    swings
}

/// Latest break of structure: a close through the most recent confirmed
/// (fractal, lagged by `lookback`) swing high/low.
#[must_use]
pub fn detect_bos(bars: &[Bar], lookback: usize) -> Option<Bos> {
    let lookback = lookback.clamp(1, 10);
    let mut last_high: Option<(i64, f64)> = None;
    let mut last_low: Option<(i64, f64)> = None;
    let mut bos: Option<Bos> = None;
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
        if let Some((t, p)) = last_low {
            if bars[i].close < p && prev_close >= p {
                bos = Some(Bos {
                    direction: "down".to_string(),
                    time: bars[i].time,
                    price: p,
                    swing_time: t,
                    swing_price: p,
                });
            }
        }
        if let Some((t, p)) = last_high {
            if bars[i].close > p && prev_close <= p {
                bos = Some(Bos {
                    direction: "up".to_string(),
                    time: bars[i].time,
                    price: p,
                    swing_time: t,
                    swing_price: p,
                });
            }
        }
    }
    bos
}

/// Trend through the last 2-3 lower highs (down) or higher lows (up).
/// The longer monotonic tail wins; ties go to the more recent swing kind.
#[must_use]
pub fn detect_trend(bars: &[Bar], lookback: usize) -> Option<TrendDetected> {
    let swings = detect_swings(bars, lookback);
    let highs: Vec<&Swing> = swings.iter().filter(|s| s.kind == "high").collect();
    let lows: Vec<&Swing> = swings.iter().filter(|s| s.kind == "low").collect();

    let decreasing_tail = |seq: &[&Swing]| -> Vec<ChartPoint> {
        // Time-order strictly decreasing: walking backwards, each older
        // swing must be HIGHER than the one collected before it.
        let mut tail: Vec<ChartPoint> = Vec::new();
        let mut prev: Option<f64> = None;
        for swing in seq.iter().rev() {
            if prev.is_some_and(|p| swing.price <= p) {
                break;
            }
            prev = Some(swing.price);
            tail.push(ChartPoint {
                time: swing.time,
                price: swing.price,
            });
            if tail.len() == 3 {
                break;
            }
        }
        tail.reverse();
        tail
    };
    let increasing_tail = |seq: &[&Swing]| -> Vec<ChartPoint> {
        // Time-order strictly increasing: walking backwards, each older
        // swing must be LOWER than the one collected before it.
        let mut tail: Vec<ChartPoint> = Vec::new();
        let mut prev: Option<f64> = None;
        for swing in seq.iter().rev() {
            if prev.is_some_and(|p| swing.price >= p) {
                break;
            }
            prev = Some(swing.price);
            tail.push(ChartPoint {
                time: swing.time,
                price: swing.price,
            });
            if tail.len() == 3 {
                break;
            }
        }
        tail.reverse();
        tail
    };

    let down = decreasing_tail(&highs);
    let up = increasing_tail(&lows);
    let pick_down = match (down.len() >= 2, up.len() >= 2) {
        (true, false) => true,
        (false, true) => false,
        (true, true) => {
            if down.len() != up.len() {
                down.len() > up.len()
            } else {
                // Tie: whichever extreme kind appeared last.
                let last_high_time = highs.last().map(|s| s.time).unwrap_or(i64::MIN);
                let last_low_time = lows.last().map(|s| s.time).unwrap_or(i64::MIN);
                last_high_time >= last_low_time
            }
        }
        (false, false) => return None,
    };
    if pick_down {
        Some(TrendDetected {
            direction: "down".to_string(),
            points: down,
        })
    } else {
        Some(TrendDetected {
            direction: "up".to_string(),
            points: up,
        })
    }
}

/// Full structure detection for a bar series.
#[must_use]
pub fn detect(bars: &[Bar], lookback: usize) -> Detected {
    let swings = detect_swings(bars, lookback);
    let bos = detect_bos(bars, lookback);
    let trend = detect_trend(bars, lookback);
    let auto_zone = detect_auto_zone(bars, &swings, &bos, &trend);
    // Classic mode: expose the trend tail under the hark JSON names too.
    let (lower_highs, higher_lows) = match &trend {
        Some(t) if t.direction == "down" => {
            let v: Vec<Swing> = t
                .points
                .iter()
                .enumerate()
                .filter_map(|(k, p)| {
                    swings
                        .iter()
                        .find(|s| s.time == p.time && (s.price - p.price).abs() < 1e-12)
                        .map(|s| {
                            let mut s = s.clone();
                            s.label = format!("LH{}", k + 1);
                            s
                        })
                })
                .collect();
            (v, Vec::new())
        }
        Some(t) => {
            let v: Vec<Swing> = t
                .points
                .iter()
                .enumerate()
                .filter_map(|(k, p)| {
                    swings
                        .iter()
                        .find(|s| s.time == p.time && (s.price - p.price).abs() < 1e-12)
                        .map(|s| {
                            let mut s = s.clone();
                            s.label = format!("HL{}", k + 1);
                            s
                        })
                })
                .collect();
            (Vec::new(), v)
        }
        None => (Vec::new(), Vec::new()),
    };
    let zone = auto_zone.clone();
    Detected {
        swings,
        bos,
        trend,
        auto_zone,
        lower_highs,
        higher_lows,
        zone,
    }
}

/// Bars shown in hark style (the reference script's `n_show`).
pub const HARK_SHOWN_BARS: usize = 110;
/// Fractal lookback used by the hark script.
pub const HARK_LOOKBACK: usize = 3;

/// Hark swing indices: a bar whose high equals the window maximum (ties
/// included, as in the Python `swings`), likewise for lows.
fn hark_swing_indices(bars: &[Bar], lookback: usize) -> (Vec<usize>, Vec<usize>) {
    let lb = lookback.clamp(1, 10);
    let mut hs = Vec::new();
    let mut ls = Vec::new();
    if bars.len() <= 2 * lb {
        return (hs, ls);
    }
    for i in lb..bars.len() - lb {
        let w = &bars[i - lb..=i + lb];
        if w.iter().any(|b| b.high > bars[i].high) {
            // not a swing high
        } else {
            hs.push(i);
        }
        if w.iter().any(|b| b.low < bars[i].low) {
            // not a swing low
        } else {
            ls.push(i);
        }
    }
    (hs, ls)
}

/// Python `lower_highs`: walk back from the newest swing high, keep each
/// older high that is higher than the last kept one, stop at 3.
fn hark_lower_high_indices(bars: &[Bar], hs: &[usize]) -> Vec<usize> {
    let mut seq: Vec<usize> = Vec::new();
    for &i in hs.iter().rev() {
        if seq.is_empty() || bars[i].high > bars[seq[seq.len() - 1]].high {
            seq.push(i);
        }
        if seq.len() == 3 {
            break;
        }
    }
    seq.reverse();
    seq
}

/// Mirror of [`hark_lower_high_indices`] for higher lows.
fn hark_higher_low_indices(bars: &[Bar], ls: &[usize]) -> Vec<usize> {
    let mut seq: Vec<usize> = Vec::new();
    for &i in ls.iter().rev() {
        if seq.is_empty() || bars[i].low < bars[seq[seq.len() - 1]].low {
            seq.push(i);
        }
        if seq.len() == 3 {
            break;
        }
    }
    seq.reverse();
    seq
}

/// Hark structure detection (reference script algorithm) on the last
/// [`HARK_SHOWN_BARS`] bars (slicing is idempotent when already sliced).
/// `lookback` is the fractal lookback (3 in the script; the caller passes
/// the spec's effective lookback).
#[must_use]
pub fn detect_hark(bars_in: &[Bar], lookback: usize) -> Detected {
    let start = bars_in.len().saturating_sub(HARK_SHOWN_BARS);
    let bars = &bars_in[start..];
    let lb = lookback.clamp(1, 10);
    let (hs, ls) = hark_swing_indices(bars, lb);

    // Swing list (time order) with classic HH/HL/LH/LL/EQH/EQL labels.
    let mut swings: Vec<Swing> = Vec::new();
    {
        let mut last_high: Option<f64> = None;
        let mut last_low: Option<f64> = None;
        let mut hi = 0usize;
        let mut li = 0usize;
        while hi < hs.len() || li < ls.len() {
            let take_high = li >= ls.len()
                || (hi < hs.len() && (li >= ls.len() || hs[hi] <= ls[li]));
            if take_high {
                let i = hs[hi];
                hi += 1;
                let label = match last_high {
                    None => "HH",
                    Some(p) if bars[i].high > p => "HH",
                    Some(p) if bars[i].high < p => "LH",
                    Some(_) => "EQH",
                };
                last_high = Some(bars[i].high);
                swings.push(Swing {
                    time: bars[i].time,
                    price: bars[i].high,
                    kind: "high".to_string(),
                    label: label.to_string(),
                });
            } else {
                let i = ls[li];
                li += 1;
                let label = match last_low {
                    None => "LL",
                    Some(p) if bars[i].low < p => "LL",
                    Some(p) if bars[i].low > p => "HL",
                    Some(_) => "EQL",
                };
                last_low = Some(bars[i].low);
                swings.push(Swing {
                    time: bars[i].time,
                    price: bars[i].low,
                    kind: "low".to_string(),
                    label: label.to_string(),
                });
            }
        }
    }

    let lh_idx = hark_lower_high_indices(bars, &hs);
    let hl_idx = hark_higher_low_indices(bars, &ls);

    // Direction: the valid (>=2) monotonic tail wins; on a tie the tail
    // whose newest point is later (mirrors "newest swing structure").
    let down: Option<bool> = if lh_idx.len() >= 2 && hl_idx.len() >= 2 {
        if lh_idx.len() != hl_idx.len() {
            Some(lh_idx.len() > hl_idx.len())
        } else {
            Some(
                lh_idx[lh_idx.len() - 1]
                    >= hl_idx[hl_idx.len() - 1],
            )
        }
    } else if lh_idx.len() >= 2 {
        Some(true)
    } else if hl_idx.len() >= 2 {
        Some(false)
    } else {
        None
    };

    let to_swings = |indices: &[usize], kind: &str, prefix: &str| -> Vec<Swing> {
        indices
            .iter()
            .enumerate()
            .map(|(k, &i)| Swing {
                time: bars[i].time,
                price: if kind == "high" { bars[i].high } else { bars[i].low },
                kind: kind.to_string(),
                label: format!("{prefix}{}", k + 1),
            })
            .collect()
    };

    let (lower_highs, higher_lows, trend, bos, zone) = match down {
        Some(true) => {
            let lhs = to_swings(&lh_idx, "high", "LH");
            let trend = Some(TrendDetected {
                direction: "down".to_string(),
                points: lhs
                    .iter()
                    .map(|s| ChartPoint { time: s.time, price: s.price })
                    .collect(),
            });
            // BOS: newest swing low after LH1 that a later close broke.
            let mut bos = None;
            if let Some(&first) = lh_idx.first() {
                for &j in ls.iter().rev() {
                    if j < first {
                        break;
                    }
                    if let Some(k) = (j + 1..bars.len()).find(|&k| bars[k].close < bars[j].low)
                    {
                        bos = Some(Bos {
                            direction: "down".to_string(),
                            time: bars[k].time,
                            price: bars[j].low,
                            swing_time: bars[j].time,
                            swing_price: bars[j].low,
                        });
                        break;
                    }
                }
            }
            let zone = lh_idx.last().map(|&i| {
                let b = &bars[i];
                AutoZone {
                    kind: "supply".to_string(),
                    from_price: b.open.max(b.close),
                    to_price: b.high,
                    time: b.time,
                    swing_time: b.time,
                    swing_price: b.high,
                }
            });
            (lhs, Vec::new(), trend, bos, zone)
        }
        Some(false) => {
            let hls = to_swings(&hl_idx, "low", "HL");
            let trend = Some(TrendDetected {
                direction: "up".to_string(),
                points: hls
                    .iter()
                    .map(|s| ChartPoint { time: s.time, price: s.price })
                    .collect(),
            });
            let mut bos = None;
            if let Some(&first) = hl_idx.first() {
                for &j in hs.iter().rev() {
                    if j < first {
                        break;
                    }
                    if let Some(k) = (j + 1..bars.len()).find(|&k| bars[k].close > bars[j].high)
                    {
                        bos = Some(Bos {
                            direction: "up".to_string(),
                            time: bars[k].time,
                            price: bars[j].high,
                            swing_time: bars[j].time,
                            swing_price: bars[j].high,
                        });
                        break;
                    }
                }
            }
            let zone = hl_idx.last().map(|&i| {
                let b = &bars[i];
                AutoZone {
                    kind: "demand".to_string(),
                    from_price: b.low,
                    to_price: b.open.min(b.close),
                    time: b.time,
                    swing_time: b.time,
                    swing_price: b.low,
                }
            });
            (Vec::new(), hls, trend, bos, zone)
        }
        None => (
            to_swings(&lh_idx, "high", "LH"),
            to_swings(&hl_idx, "low", "HL"),
            None,
            None,
            None,
        ),
    };

    Detected {
        swings,
        bos,
        trend,
        auto_zone: zone.clone(),
        lower_highs,
        higher_lows,
        zone,
    }
}

/// Render a chart and return PNG bytes.
pub fn render(spec: &ChartSpec, bars: &[Bar]) -> Result<Vec<u8>> {
    Ok(render_with_detected(spec, bars)?.0)
}

/// Spec clone for drawing an explained method: injects the analysed trade
/// plan as a `trade` annotation (unless the caller already drew the same
/// plan), so the existing hark/classic trade boxes and chips render it.
fn spec_with_analysis_trade(spec: &ChartSpec, analysis: &Analysis) -> ChartSpec {
    let mut draw_spec = spec.clone();
    if spec.method.is_explained() {
        if let Some(t) = &analysis.trade {
            let exists = draw_spec.annotations.iter().any(|a| {
                matches!(a, Annotation::Trade { entry, stop_loss, take_profit, .. }
                    if *entry == t.entry && *stop_loss == t.stop_loss && *take_profit == t.take_profit)
            });
            if !exists {
                draw_spec.annotations.push(Annotation::Trade {
                    side: t.side.clone(),
                    entry: t.entry,
                    stop_loss: t.stop_loss,
                    take_profit: t.take_profit,
                    time: None,
                    label: None,
                });
            }
        }
    }
    draw_spec
}

/// Render a chart, returning PNG bytes plus everything `auto` detected
/// (computed even when `auto` is off; only drawn when enabled).
/// In hark style only the last [`HARK_SHOWN_BARS`] bars are detected/drawn
/// (the caller/`count` still caps how many bars are loaded).
pub fn render_with_detected(spec: &ChartSpec, bars: &[Bar]) -> Result<(Vec<u8>, Detected)> {
    let (png, detected, _analysis) = render_with_analysis(spec, bars)?;
    Ok((png, detected))
}

/// Render a chart and also return the explained analysis for the spec's
/// `method` (computed on exactly the bars drawn). For the full methods
/// (`price_action` / `smc`) the hark renderer draws the analysed object
/// shapes and injects the analysed trade plan; numbered badges and the
/// legend panel under the plot are **opt-in** via `"legend": true`
/// (default off — full reasons stay in the JSON `analysis` either way).
/// The default `smc_lite` method renders exactly as before.
pub fn render_with_analysis(
    spec: &ChartSpec,
    bars: &[Bar],
) -> Result<(Vec<u8>, Detected, Analysis)> {
    let bars = normalise_bars(bars);
    validate(spec, &bars)?;
    let (shown, detected) = if spec.style == ChartStyle::Hark {
        let start = bars.len().saturating_sub(HARK_SHOWN_BARS);
        let shown = &bars[start..];
        (shown, detect_hark(shown, spec.effective_lookback()))
    } else {
        (&bars[..], detect(&bars, spec.effective_lookback()))
    };
    let analysis = analyse_bars(
        &spec.symbol,
        spec.method,
        shown,
        spec.effective_lookback(),
        Some(&detected),
    );
    let draw_spec = spec_with_analysis_trade(spec, &analysis);
    let for_draw = if spec.method.is_explained() {
        Some(&analysis)
    } else {
        None
    };
    let png = render::draw(&draw_spec, shown, &detected, for_draw)?;
    Ok((png, detected, analysis))
}

/// Hark label layout for a spec + bars pair: the exact label rectangles
/// `draw_hark` plots (after collision resolution), plus the price-axis
/// label area and plot rectangle. Hark style only; classic specs are an
/// `InvalidSpec` error. Shares its planning code with the renderer, so
/// layout assertions on the result describe the rendered PNG.
pub fn hark_label_layout(spec: &ChartSpec, bars: &[Bar]) -> Result<HarkLabelLayout> {
    if spec.style == ChartStyle::Classic {
        return Err(ChartError::InvalidSpec(
            "hark_label_layout requires style \"hark\" or \"target\"".into(),
        ));
    }
    let bars = normalise_bars(bars);
    validate(spec, &bars)?;
    let (shown, detected): (&[Bar], Detected) = if spec.style == ChartStyle::Hark {
        let start = bars.len().saturating_sub(HARK_SHOWN_BARS);
        let shown = &bars[start..];
        (shown, detect_hark(shown, spec.effective_lookback()))
    } else {
        (&bars[..], detect(&bars, spec.effective_lookback()))
    };
    let analysis = analyse_bars(
        &spec.symbol,
        spec.method,
        shown,
        spec.effective_lookback(),
        Some(&detected),
    );
    let draw_spec = spec_with_analysis_trade(spec, &analysis);
    let for_draw = if spec.method.is_explained() {
        Some(&analysis)
    } else {
        None
    };
    if spec.style == ChartStyle::Target {
        let plan = render::plan_target(&draw_spec, shown, &detected, for_draw)?;
        return Ok(HarkLabelLayout {
            labels: plan
                .labels
                .iter()
                .map(|l| PlottedLabel {
                    text: l.text.clone(),
                    rect: l.rect,
                    kind: l.kind.to_string(),
                })
                .collect(),
            axis_label_rect: plan.axis_label_rect,
            plot_rect: plan.plot_rect,
            zone_rect: plan.zone_rect,
        });
    }
    let plan = render::plan_hark(&draw_spec, shown, &detected, for_draw)?;
    Ok(HarkLabelLayout {
        labels: plan
            .labels
            .iter()
            .map(|l| PlottedLabel {
                text: l.text.clone(),
                rect: l.rect,
                kind: l.kind.to_string(),
            })
            .collect(),
        axis_label_rect: plan.axis_label_rect,
        plot_rect: plan.plot_rect,
        zone_rect: None,
    })
}

/// Risk:reward ratio of a trade plan (`|tp-entry| / |entry-sl|`).
#[must_use]
pub fn reward_risk(entry: f64, stop_loss: f64, take_profit: f64) -> f64 {
    let risk = (entry - stop_loss).abs();
    if risk <= 0.0 || !risk.is_finite() {
        return 0.0;
    }
    (take_profit - entry).abs() / risk
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 150-bar downtrend with a pullback: peaks at i=20/55/90/120 getting
    /// lower, then a drop through the last higher low (BOS down).
    pub(crate) fn fixture_bars() -> Vec<Bar> {
        let anchors: [(usize, f64); 9] = [
            (0, 1.2700),
            (20, 1.2840),
            (38, 1.2620),
            (55, 1.2760),
            (73, 1.2560),
            (90, 1.2690),
            (105, 1.2500),
            (120, 1.2600),
            (149, 1.2380),
        ];
        let mut bars = Vec::new();
        let start: i64 = 1_700_000_000;
        for i in 0..150usize {
            let mut price = anchors[anchors.len() - 1].1;
            for w in anchors.windows(2) {
                let (i0, p0) = w[0];
                let (i1, p1) = w[1];
                if i >= i0 && i <= i1 {
                    let t = (i - i0) as f64 / (i1 - i0) as f64;
                    price = p0 + (p1 - p0) * t;
                    break;
                }
            }
            let wiggle = ((i as f64) * 0.9).sin() * 0.00018;
            let open = price;
            let close = price + wiggle;
            bars.push(Bar {
                time: start + (i as i64) * 3600,
                open,
                high: price.max(close) + 0.0004,
                low: price.min(close) - 0.0004,
                close,
            });
        }
        bars
    }

    #[test]
    fn resolve_label_rect_avoids_obstacle_near_anchor() {
        // A label desired on top of a chip (the EURUSD BOS-vs-Entry case)
        // must land clear of the chip, inside the bounds, near its anchor.
        let desired = LabelRect { x: 880.0, y: 493.0, w: 99.0, h: 14.0 };
        let chip = LabelRect { x: 970.0, y: 491.0, w: 127.0, h: 18.0 };
        let bounds = LabelRect { x: 14.0, y: 60.0, w: 1220.0, h: 676.0 };
        let moved = resolve_label_rect(&desired, (875.0, 500.0), &[chip], bounds, 2.0);
        assert!(!moved.overlaps(&chip, 0.0), "label still on chip: {moved:?}");
        assert!(
            moved.x >= bounds.x && moved.y >= bounds.y && moved.x1() <= bounds.x1() && moved.y1() <= bounds.y1(),
            "label out of bounds: {moved:?}"
        );
        let shift = (moved.x - desired.x).abs() + (moved.y - desired.y).abs();
        assert!(shift < 120.0, "label moved too far from its line: {shift} -> {moved:?}");
        // No obstacle: the desired rect is kept exactly.
        let free = resolve_label_rect(&desired, (875.0, 500.0), &[], bounds, 2.0);
        assert_eq!(free, desired);
    }

    #[test]
    fn fixture_has_lower_highs_and_bos() {
        let bars = fixture_bars();
        let detected = detect(&bars, 3);
        let highs: Vec<&Swing> = detected.swings.iter().filter(|s| s.kind == "high").collect();
        let lh = highs.iter().filter(|s| s.label == "LH").count();
        assert!(lh >= 2, "expected >=2 LH, got {lh}: {highs:?}");
        let bos = detected.bos.expect("BOS expected");
        assert_eq!(bos.direction, "down");
        assert!(detected.trend.is_some(), "trend expected");
        assert_eq!(detected.trend.as_ref().unwrap().direction, "down");
        assert!(detected.trend.as_ref().unwrap().points.len() >= 2);
    }

    #[test]
    fn spec_from_json_aliases_and_trade_rr() {
        let spec = ChartSpec::from_json_value(&json!({
            "symbol": "GBPUSD", "timeframe": "H1", "auto": {"lookback": 2},
            "annotations": [
                {"type": "hline", "price": 1.27, "label": "Supply", "style": "dashed", "color": "#f59e0b"},
                {"type": "trade", "side": "sell", "entry": 1.26, "stopLoss": 1.265, "takeProfit": 1.25},
                {"type": "zone", "fromPrice": 1.28, "toPrice": 1.275, "label": "Zone"},
                {"type": "marker", "time": 1700003600, "price": 1.26, "text": "LH"},
                {"type": "trendline", "points": [[1700000000, 1.28], [1700100000, 1.25]], "extend": true}
            ]
        }))
        .expect("spec parses");
        assert_eq!(spec.annotations.len(), 5);
        assert_eq!(spec.effective_lookback(), 2);
        assert!((reward_risk(1.26, 1.265, 1.25) - 2.0).abs() < 1e-9);
        let bad = ChartSpec::from_json_value(&json!({
            "annotations": [{"type": "trade", "side": "buy", "entry": 1.0, "sl": 1.0, "tp": 1.1}]
        }));
        assert!(matches!(bad, Err(ChartError::InvalidSpec(_))));
        let bad2 = ChartSpec::from_json_value(&json!({
            "annotations": [{"type": "nope", "price": 1.0}]
        }));
        assert!(matches!(bad2, Err(ChartError::InvalidSpec(_))));
    }

    #[test]
    fn bar_time_ms_and_iso() {
        let b = Bar::from_json_value(&json!({
            "time": 1_700_003_600_000u64, "open": 1.0, "high": 1.1, "low": 0.9, "close": 1.05
        }))
        .expect("ms bar");
        assert_eq!(b.time, 1_700_003_600);
        let b2 = Bar::from_json_value(&json!({
            "time": "2023-11-14T23:00:00Z", "open": 1.0, "high": 1.1, "low": 0.9, "close": 1.05
        }))
        .expect("iso bar");
        assert_eq!(b2.time, 1_700_002_800);
    }

    #[test]
    fn validate_caps() {
        let bars = fixture_bars();
        let mut spec = ChartSpec::default();
        validate(&spec, &bars).expect("fixture validates");
        let many: Vec<Bar> = (0..1001)
            .map(|i| Bar {
                time: i,
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 1.0,
            })
            .collect();
        assert!(matches!(
            validate(&spec, &many),
            Err(ChartError::TooManyBars(1001))
        ));
        spec.annotations = (0..101)
            .map(|_| Annotation::Hline {
                price: 1.0,
                label: None,
                color: None,
                style: LineStyle::Solid,
            })
            .collect();
        assert!(matches!(
            validate(&spec, &bars),
            Err(ChartError::TooManyAnnotations(101))
        ));
        assert!(matches!(validate(&spec, &[]), Err(ChartError::EmptyBars)));
    }

    #[test]
    fn swing_labels_and_auto_zone_parsing() {
        let spec = ChartSpec::from_json_value(&json!({
            "symbol": "EURUSD", "timeframe": "H1", "auto": true, "style": "classic",
            "swingLabels": "all", "autoZone": false
        }))
        .expect("parse");
        assert_eq!(spec.swing_labels, SwingLabels::All);
        assert!(!spec.auto_zone);
        assert_eq!(spec.style, ChartStyle::Classic);
        assert_eq!(spec.effective_lookback(), 5, "classic H1 auto default is 5");
        // Default style is target with the explained SMC method on H1
        // (timeframe default lookback 5); explicit hark keeps lookback 3 and
        // the legacy smc_lite method.
        let target = ChartSpec::from_json_value(&json!({
            "symbol": "EURUSD", "timeframe": "H1", "auto": true
        }))
        .expect("parse target");
        assert_eq!(target.style, ChartStyle::Target);
        assert_eq!(target.method, AnalysisMethod::Smc);
        assert_eq!(target.effective_lookback(), 5, "target H1 default is 5");
        let hark = ChartSpec::from_json_value(&json!({
            "symbol": "EURUSD", "timeframe": "H1", "auto": true, "style": "hark"
        }))
        .expect("parse hark");
        assert_eq!(hark.style, ChartStyle::Hark);
        assert_eq!(hark.method, AnalysisMethod::SmcLite);
        assert_eq!(hark.effective_lookback(), 3, "hark lookback is 3");
        let bad = ChartSpec::from_json_value(&json!({"style": "fancy"}));
        let err = bad.expect_err("bad style");
        assert!(matches!(err, ChartError::InvalidSpec(_)), "{err:?}");
        assert_eq!(
            err.to_string(),
            "invalid chart spec: style must be \"target\"|\"hark\"|\"classic\", got 'fancy'"
        );
        let spec2 = ChartSpec::from_json_value(&json!({
            "symbol": "EURUSD", "timeframe": "M15", "auto": true
        }))
        .expect("parse2");
        assert_eq!(spec2.swing_labels, SwingLabels::Key, "default key");
        assert!(spec2.auto_zone, "autoZone defaults true");
        assert_eq!(spec2.effective_lookback(), 3, "non-H1 default is 3");
        let explicit = ChartSpec::from_json_value(&json!({
            "symbol": "EURUSD", "timeframe": "H1", "auto": {"lookback": 2},
            "swingLabels": "none"
        }))
        .expect("explicit");
        assert_eq!(explicit.effective_lookback(), 2);
        assert_eq!(explicit.swing_labels, SwingLabels::None);
        let bad = ChartSpec::from_json_value(&json!({"swingLabels": "sometimes"}));
        assert!(matches!(bad, Err(ChartError::InvalidSpec(_))), "{bad:?}");
    }

    #[test]
    fn price_formatting_and_trade_labels_are_ascii() {
        assert_eq!(price_decimals("EURUSD", 1.0775), 5);
        assert_eq!(price_decimals("USDJPY", 151.25), 3);
        assert_eq!(price_decimals("XAUUSD", 3712.0), 2);
        assert_eq!(price_decimals("USTEC", 21000.0), 2);
        assert_eq!(fmt_price("EURUSD", 1.0775), "1.07750");
        let (entry, sl, tp) = trade_label_texts("EURUSD", 1.0775, 1.0797, 1.0731, None);
        assert_eq!(entry, "Entry 1.07750");
        assert_eq!(sl, "SL 1.07970 (22.0 pips)");
        assert_eq!(tp, "TP 1.07310 (44.0 pips)  1:2.00R");
        for t in [&entry, &sl, &tp] {
            assert!(t.is_ascii(), "label not ASCII: {t}");
            assert!(!t.contains('?'), "label has garbage: {t}");
        }
        let (_, xsl, xtp) = trade_label_texts("XAUUSD", 3712.0, 3750.0, 3636.0, None);
        assert_eq!(xsl, "SL 3750.00 (380.0 pips)");
        assert_eq!(xtp, "TP 3636.00 (760.0 pips)  1:2.00R");
    }

    #[test]
    fn hark_trade_labels_integer_pips() {
        let (entry, sl, tp) = trade_label_texts_hark("EURUSD", 1.0775, 1.0797, 1.0731, None);
        assert_eq!(entry, "Entry 1.07750");
        assert_eq!(sl, "SL 1.07970 (22 pips)");
        assert_eq!(tp, "TP 1.07310 (44 pips)  1:2.0R");
        let (_, xsl, xtp) = trade_label_texts_hark("XAUUSD", 3712.0, 3750.0, 3636.0, None);
        assert_eq!(xsl, "SL 3750.00 (380 pips)");
        assert_eq!(xtp, "TP 3636.00 (760 pips)  1:2.0R");
        let (_, jsl, _) = trade_label_texts_hark("USDJPY", 151.0, 151.22, 150.78, None);
        assert_eq!(jsl, "SL 151.220 (22 pips)");
    }

    #[test]
    fn key_swings_at_most_four_and_auto_zone() {
        let bars = fixture_bars();
        let detected = detect(&bars, 5);
        let key = key_swings(&detected);
        assert!(
            key.len() <= 4,
            "key swings must be <= 4, got {}: {key:?}",
            key.len()
        );
        assert!(!key.is_empty(), "expected key swings: {detected:?}");
        let all = labelled_swings(&detected, SwingLabels::All);
        assert_eq!(all.len(), detected.swings.len());
        assert!(labelled_swings(&detected, SwingLabels::None).is_empty());
        let zone = detected.auto_zone.expect("auto zone expected");
        assert_eq!(zone.kind, "supply");
        assert!(zone.from_price < zone.to_price);
        assert_eq!(zone.time, zone.swing_time);
        // Labelling texts are pure ASCII.
        for s in &key {
            assert!(s.label.is_ascii(), "swing label not ASCII: {}", s.label);
        }
    }

    #[test]
    fn stack_label_rects_never_overlap() {
        let mut rects = vec![
            LabelRect { x: 100.0, y: 100.0, w: 120.0, h: 18.0 },
            LabelRect { x: 100.0, y: 104.0, w: 120.0, h: 18.0 },
            LabelRect { x: 100.0, y: 108.0, w: 120.0, h: 18.0 },
            LabelRect { x: 100.0, y: 300.0, w: 120.0, h: 18.0 },
            // Different x column: may stay put relative to the first column.
            LabelRect { x: 400.0, y: 102.0, w: 80.0, h: 18.0 },
        ];
        stack_label_rects(&mut rects, 50.0, 400.0, 2.0);
        for r in &rects {
            assert!(r.y >= 50.0 && r.y1() <= 400.0, "rect out of bounds: {r:?}");
        }
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(
                    !rects[i].overlaps(&rects[j], 0.0),
                    "labels overlap: {:?} vs {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
        // Bottom overflow pulls the stack back up inside the bounds.
        let mut tight: Vec<LabelRect> = (0..5)
            .map(|k| LabelRect {
                x: 0.0,
                y: 180.0 + k as f64,
                w: 90.0,
                h: 18.0,
            })
            .collect();
        stack_label_rects(&mut tight, 0.0, 200.0, 2.0);
        for (i, r) in tight.iter().enumerate() {
            assert!(r.y >= 0.0 && r.y1() <= 200.0, "tight rect {i} oob: {r:?}");
            for o in tight.iter().skip(i + 1) {
                assert!(!r.overlaps(o, 0.0), "tight overlap {r:?} vs {o:?}");
            }
        }
    }

    #[test]
    fn matched_swing_for_zone_start() {
        let bars = fixture_bars();
        let swings = detect_swings(&bars, 3);
        let t = matched_swing_time(&swings, 1.2700, 1.2900)
            .expect("a swing inside the band");
        assert!(swings.iter().any(|s| s.time == t));
        assert_eq!(matched_swing_time(&swings, 9.0, 9.1), None);
    }
}
