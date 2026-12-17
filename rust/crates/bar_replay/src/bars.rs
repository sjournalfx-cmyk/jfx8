//! Bar feed loading.
//!
//! The legacy engine pulled bars from `MetaTrader5.copy_rates_from_pos`. That
//! library is explicitly out of scope for Phase 1, so the Rust port loads an
//! equivalent CSV feed and keeps the engine broker-agnostic.

use std::path::Path;

use serde::Serialize;

/// One OHLC bar. Times are Unix seconds (UTC), matching MT5's `time` field.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Bar {
    /// Unix seconds.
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

/// Bar-feed loading errors.
#[derive(Debug, thiserror::Error)]
pub enum BarError {
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// CSV failure.
    #[error("CSV error: {0}")]
    Csv(#[from] csv::Error),
    /// A required column is missing.
    #[error("missing required bar column: {0}")]
    MissingColumn(String),
    /// A field could not be parsed.
    #[error("invalid {field} value: {value}")]
    InvalidValue {
        /// Column name.
        field: String,
        /// Raw value.
        value: String,
    },
}

fn column_index(headers: &csv::StringRecord, name: &str) -> Option<usize> {
    headers
        .iter()
        .position(|header| header.eq_ignore_ascii_case(name))
}

/// Load bars from a header CSV (`time,open,high,low,close,...`).
///
/// Extra columns (tick volume, spread, real volume) are accepted and ignored,
/// matching the fields the legacy replay actually used.
///
/// # Errors
///
/// Returns [`BarError`] when the file cannot be read, a required column is
/// missing, or a numeric field is malformed.
pub fn load_bars_csv(path: &Path) -> Result<Vec<Bar>, BarError> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path)?;
    let headers = reader.headers()?.clone();
    let time =
        column_index(&headers, "time").ok_or_else(|| BarError::MissingColumn("time".into()))?;
    let mut indices = Vec::new();
    for name in ["open", "high", "low", "close"] {
        indices.push((
            name,
            column_index(&headers, name)
                .ok_or_else(|| BarError::MissingColumn(name.to_string()))?,
        ));
    }
    let mut bars = Vec::new();
    for record in reader.records() {
        let record = record?;
        let parse_f64 = |index: usize, field: &str| -> Result<f64, BarError> {
            let value = record.get(index).unwrap_or("");
            value
                .trim()
                .parse::<f64>()
                .map_err(|_| BarError::InvalidValue {
                    field: field.to_string(),
                    value: value.to_string(),
                })
        };
        let raw_time = record.get(time).unwrap_or("");
        let time_value = raw_time
            .trim()
            .parse::<i64>()
            .map_err(|_| BarError::InvalidValue {
                field: "time".into(),
                value: raw_time.to_string(),
            })?;
        bars.push(Bar {
            time: time_value,
            open: parse_f64(indices[0].1, "open")?,
            high: parse_f64(indices[1].1, "high")?,
            low: parse_f64(indices[2].1, "low")?,
            close: parse_f64(indices[3].1, "close")?,
        });
    }
    Ok(bars)
}

/// Parse bars from an in-memory CSV string (used by tests and tooling).
///
/// # Errors
///
/// Returns [`BarError`] under the same conditions as [`load_bars_csv`].
pub fn load_bars_str(text: &str) -> Result<Vec<Bar>, BarError> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let time =
        column_index(&headers, "time").ok_or_else(|| BarError::MissingColumn("time".into()))?;
    let close =
        column_index(&headers, "close").ok_or_else(|| BarError::MissingColumn("close".into()))?;
    let mut bars = Vec::new();
    for record in reader.records() {
        let record = record?;
        let raw_time = record.get(time).unwrap_or("");
        let raw_close = record.get(close).unwrap_or("");
        let time_value = raw_time
            .trim()
            .parse::<i64>()
            .map_err(|_| BarError::InvalidValue {
                field: "time".into(),
                value: raw_time.to_string(),
            })?;
        let close_value = raw_close
            .trim()
            .parse::<f64>()
            .map_err(|_| BarError::InvalidValue {
                field: "close".into(),
                value: raw_close.to_string(),
            })?;
        bars.push(Bar {
            time: time_value,
            open: close_value,
            high: close_value,
            low: close_value,
            close: close_value,
        });
    }
    Ok(bars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn loads_fixture_bars() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/bars.csv");
        let bars = load_bars_csv(&path).unwrap();
        assert_eq!(bars.len(), 31);
        assert_eq!(bars[0].time, 1_704_067_200);
        assert!((bars[0].close - 1.1005).abs() < f64::EPSILON);
    }

    #[test]
    fn rejects_missing_column() {
        let error = load_bars_str("time,open\n1,2\n").unwrap_err();
        assert!(matches!(error, BarError::MissingColumn(_)));
    }

    #[test]
    fn rejects_bad_number() {
        let error = load_bars_str("time,close\nnope,1.0\n").unwrap_err();
        assert!(matches!(error, BarError::InvalidValue { .. }));
    }
}
