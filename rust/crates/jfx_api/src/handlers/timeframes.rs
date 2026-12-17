//! cTrader timeframe tables + timestamp parsing (from `candlesHandler.ts`).

pub const TIMEFRAME_PERIODS: &[(&str, i64)] = &[
    ("M1", 1),
    ("M2", 2),
    ("M3", 3),
    ("M4", 4),
    ("M5", 5),
    ("M10", 6),
    ("M15", 7),
    ("M30", 8),
    ("H1", 9),
    ("H4", 10),
    ("D1", 11),
    ("W1", 12),
    ("MN1", 13),
];

pub const TIMEFRAME_ALIASES: &[(&str, &str)] = &[
    ("1M", "M1"),
    ("2M", "M2"),
    ("3M", "M3"),
    ("4M", "M4"),
    ("5M", "M5"),
    ("10M", "M10"),
    ("15M", "M15"),
    ("30M", "M30"),
    ("1H", "H1"),
    ("4H", "H4"),
    ("1D", "D1"),
    ("1W", "W1"),
    ("1MN", "MN1"),
    ("MN", "MN1"),
];

/// All canonical timeframes (TS `ALLOWED_TIMEFRAMES`).
#[must_use]
pub fn allowed_timeframes() -> Vec<String> {
    TIMEFRAME_PERIODS
        .iter()
        .map(|(name, _)| name.to_string())
        .collect()
}

pub fn resolve_timeframe(raw: &str) -> Option<(String, i64)> {
    let norm = raw.trim().to_uppercase();
    let canonical = TIMEFRAME_ALIASES
        .iter()
        .find(|(alias, _)| *alias == norm)
        .map(|(_, canon)| *canon)
        .unwrap_or(norm.as_str());
    TIMEFRAME_PERIODS
        .iter()
        .find(|(name, _)| *name == canonical)
        .map(|(name, period)| (name.to_string(), *period))
}

pub fn to_timestamp_ms(value: Option<&str>) -> Option<i64> {
    let parsed: f64 = value?.trim().parse().ok()?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return None;
    }
    Some(if parsed < 1e12 {
        (parsed * 1000.0).round() as i64
    } else {
        parsed.round() as i64
    })
}
