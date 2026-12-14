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
//! No system fonts and no native libraries: glyphs are an embedded bitmap
//! font (`font_data`, extracted offline from DejaVu Sans Mono) rasterised
//! into a 2x supersampled RGB buffer, downsampled and PNG-encoded in pure
//! Rust (`flate2`).

mod font_data;
mod render;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Maximum bars accepted by validation (mirrors the HTTP route cap).
pub const MAX_BARS: usize = 1000;
/// Maximum annotations accepted by validation.
pub const MAX_ANNOTATIONS: usize = 100;
/// Default fractal lookback for swing detection.
pub const DEFAULT_LOOKBACK: usize = 3;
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

/// `auto` option: `true`, or `{"lookback": 3}` (a.k.a. `swingLookback`).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum AutoSpec {
    /// Disabled.
    #[default]
    Off,
    /// Enabled with a fractal lookback (bars each side).
    On {
        /// Fractal lookback.
        lookback: usize,
    },
}

impl AutoSpec {
    /// Enabled?
    #[must_use]
    pub fn enabled(&self) -> bool {
        matches!(self, Self::On { .. })
    }

    /// Fractal lookback in use.
    #[must_use]
    pub fn lookback(&self) -> usize {
        match self {
            Self::Off => DEFAULT_LOOKBACK,
            Self::On { lookback } => (*lookback).clamp(1, 10),
        }
    }

    fn from_value(value: Option<&Value>) -> Self {
        match value {
            Some(Value::Bool(true)) => Self::On {
                lookback: DEFAULT_LOOKBACK,
            },
            Some(Value::Object(map)) => {
                let lookback = map
                    .get("lookback")
                    .or_else(|| map.get("swingLookback"))
                    .or_else(|| map.get("swing_lookback"))
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_LOOKBACK as u64) as usize;
                Self::On {
                    lookback: lookback.clamp(1, 10),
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
            Self::On { lookback } => {
                serde_json::json!({ "lookback": lookback }).serialize(serializer)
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
    /// Auto structure detection.
    #[serde(default)]
    pub auto: AutoSpec,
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
            auto: AutoSpec::Off,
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
        let mut lookback = value
            .get("lookback")
            .or_else(|| value.get("swingLookback"))
            .or_else(|| value.get("swing_lookback"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let mut auto = AutoSpec::from_value(value.get("auto"));
        if let Some(n) = lookback {
            lookback = Some(n.clamp(1, 10));
            if auto.enabled() {
                auto = AutoSpec::On { lookback: n.clamp(1, 10) };
            }
        }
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
            timeframe: value
                .get("timeframe")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(default_timeframe),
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
            auto,
            lookback,
            annotations,
            bars,
        })
    }

    /// Effective fractal lookback (spec override > auto config > default).
    #[must_use]
    pub fn effective_lookback(&self) -> usize {
        self.lookback
            .map(|n| n.clamp(1, 10))
            .unwrap_or_else(|| self.auto.lookback())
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

/// Everything `auto` detected (always computed; only drawn when enabled).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Detected {
    /// Fractal swings in time order.
    pub swings: Vec<Swing>,
    /// Latest break of structure, if any.
    pub bos: Option<Bos>,
    /// Trendline through the last lower highs / higher lows, if any.
    pub trend: Option<TrendDetected>,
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
    Detected {
        swings: detect_swings(bars, lookback),
        bos: detect_bos(bars, lookback),
        trend: detect_trend(bars, lookback),
    }
}

/// Render a chart and return PNG bytes.
pub fn render(spec: &ChartSpec, bars: &[Bar]) -> Result<Vec<u8>> {
    Ok(render_with_detected(spec, bars)?.0)
}

/// Render a chart, returning PNG bytes plus everything `auto` detected
/// (computed even when `auto` is off; only drawn when enabled).
pub fn render_with_detected(spec: &ChartSpec, bars: &[Bar]) -> Result<(Vec<u8>, Detected)> {
    let bars = normalise_bars(bars);
    validate(spec, &bars)?;
    let detected = detect(&bars, spec.effective_lookback());
    let png = render::draw(spec, &bars, &detected)?;
    Ok((png, detected))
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
}
