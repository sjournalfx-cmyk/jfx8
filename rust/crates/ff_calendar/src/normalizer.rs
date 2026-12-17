//! Event normalization: raw text maps → the stable [`CalendarRow`] schema.
//!
//! This ports `scripts/forexfactory/normalizer.py`. The legacy dictionary is
//! replaced by a typed struct that always carries both the legacy column names
//! and the canonical lowercase columns, so downstream CSV/JSON consumers keep
//! working unchanged.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;
use serde::Serialize;

use crate::datetime_parse::{isoformat, isoformat_utc, parse_event_datetime, parse_ics_datetime};

/// Legacy CSV columns kept for backward compatibility.
pub const LEGACY_COLUMNS: [&str; 8] = [
    "DateTime", "Currency", "Impact", "Event", "Actual", "Forecast", "Previous", "Detail",
];

/// Canonical lowercase columns added by the normalizer.
pub const NORMALIZED_COLUMNS: [&str; 13] = [
    "date",
    "time",
    "datetime_local",
    "datetime_utc",
    "currency",
    "impact",
    "event",
    "actual",
    "forecast",
    "previous",
    "source",
    "source_url",
    "detail_url",
];

/// Full public CSV schema: legacy columns followed by canonical columns.
pub const CSV_COLUMNS: [&str; 21] = [
    "DateTime",
    "Currency",
    "Impact",
    "Event",
    "Actual",
    "Forecast",
    "Previous",
    "Detail",
    "date",
    "time",
    "datetime_local",
    "datetime_utc",
    "currency",
    "impact",
    "event",
    "actual",
    "forecast",
    "previous",
    "source",
    "source_url",
    "detail_url",
];

/// A single normalized economic-calendar event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CalendarRow {
    /// Legacy timestamp (`datetime_local`).
    #[serde(rename = "DateTime")]
    pub date_time: String,
    /// Legacy currency (uppercased).
    #[serde(rename = "Currency")]
    pub currency_legacy: String,
    /// Legacy impact text.
    #[serde(rename = "Impact")]
    pub impact_legacy: String,
    /// Legacy event title.
    #[serde(rename = "Event")]
    pub event_legacy: String,
    /// Legacy actual value.
    #[serde(rename = "Actual")]
    pub actual_legacy: String,
    /// Legacy forecast value.
    #[serde(rename = "Forecast")]
    pub forecast_legacy: String,
    /// Legacy previous value.
    #[serde(rename = "Previous")]
    pub previous_legacy: String,
    /// Legacy detail blob.
    #[serde(rename = "Detail")]
    pub detail: String,
    /// ISO date (`YYYY-MM-DD`).
    pub date: String,
    /// Local clock time (`HH:MM:SS`).
    pub time: String,
    /// Zoned local timestamp.
    pub datetime_local: String,
    /// UTC timestamp.
    pub datetime_utc: String,
    /// Uppercased currency code.
    pub currency: String,
    /// Impact text.
    pub impact: String,
    /// Event title.
    pub event: String,
    /// Actual value.
    pub actual: String,
    /// Forecast value.
    pub forecast: String,
    /// Previous value.
    pub previous: String,
    /// Data source label.
    pub source: String,
    /// Source page URL.
    pub source_url: String,
    /// Per-event detail URL.
    pub detail_url: String,
}

/// Raw provider event: case-preserving string map.
pub type RawEvent = BTreeMap<String, String>;

fn trimmed(value: Option<&String>) -> String {
    value.map_or_else(String::new, |inner| inner.trim().to_string())
}

/// Return the first key whose raw value is non-empty, matching Python `or`.
fn first_nonempty(raw: &RawEvent, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = raw.get(*key) {
            if !value.is_empty() {
                return value.trim().to_string();
            }
        }
    }
    String::new()
}

/// Normalize one raw event into the public [`CalendarRow`] schema.
#[must_use]
pub fn normalize_event(raw: &RawEvent, tz: Tz, default_source: &str) -> CalendarRow {
    let raw_date = first_nonempty(raw, &["date", "Date"]);
    let mut datetime_value = first_nonempty(raw, &["datetime", "date_iso", "DateTime"]);
    if datetime_value.is_empty() && raw_date.contains('T') {
        datetime_value.clone_from(&raw_date);
    }
    let time_value = first_nonempty(raw, &["time", "Time"]);
    let dt = parse_event_datetime(&datetime_value, tz, Some(&raw_date), Some(&time_value));

    let datetime_local = dt
        .as_ref()
        .map_or_else(|| trimmed(raw.get("datetime_local")), isoformat);
    let datetime_utc = dt
        .as_ref()
        .map_or_else(|| trimmed(raw.get("datetime_utc")), isoformat_utc);
    let date = dt.as_ref().map_or_else(
        || first_nonempty(raw, &["date", "Date"]),
        |value| value.format("%Y-%m-%d").to_string(),
    );
    let time = dt.as_ref().map_or_else(
        || first_nonempty(raw, &["time", "Time"]),
        |value| value.format("%H:%M:%S").to_string(),
    );

    let currency =
        first_nonempty(raw, &["currency", "country", "Country", "Currency"]).to_uppercase();
    let impact = first_nonempty(raw, &["impact", "Impact"]);
    let event = first_nonempty(raw, &["event", "title", "Title", "Event"]);
    let actual = first_nonempty(raw, &["actual", "Actual"]);
    let forecast = first_nonempty(raw, &["forecast", "Forecast"]);
    let previous = first_nonempty(raw, &["previous", "Previous"]);
    let detail = first_nonempty(raw, &["detail", "Detail"]);
    let source_url = first_nonempty(raw, &["source_url", "url", "URL"]);
    let detail_url = first_nonempty(raw, &["detail_url"]);
    let detail_url = if detail_url.is_empty() {
        source_url.clone()
    } else {
        detail_url
    };
    let source = {
        let value = first_nonempty(raw, &["source"]);
        if value.is_empty() {
            default_source.trim().to_string()
        } else {
            value
        }
    };

    CalendarRow {
        date_time: datetime_local.clone(),
        currency_legacy: currency.clone(),
        impact_legacy: impact.clone(),
        event_legacy: event.clone(),
        actual_legacy: actual.clone(),
        forecast_legacy: forecast.clone(),
        previous_legacy: previous.clone(),
        detail: detail.clone(),
        date,
        time,
        datetime_local,
        datetime_utc,
        currency,
        impact,
        event,
        actual,
        forecast,
        previous,
        source,
        source_url,
        detail_url,
    }
}

/// Normalize a slice of raw events.
#[must_use]
pub fn normalize_events(events: &[RawEvent], tz: Tz, default_source: &str) -> Vec<CalendarRow> {
    events
        .iter()
        .map(|event| normalize_event(event, tz, default_source))
        .collect()
}

/// Build a row from named columns (used when reading an existing CSV).
#[must_use]
pub fn row_from_columns(columns: &BTreeMap<String, String>) -> CalendarRow {
    let get = |key: &str| columns.get(key).cloned().unwrap_or_default();
    CalendarRow {
        date_time: get("DateTime"),
        currency_legacy: get("Currency"),
        impact_legacy: get("Impact"),
        event_legacy: get("Event"),
        actual_legacy: get("Actual"),
        forecast_legacy: get("Forecast"),
        previous_legacy: get("Previous"),
        detail: get("Detail"),
        date: get("date"),
        time: get("time"),
        datetime_local: get("datetime_local"),
        datetime_utc: get("datetime_utc"),
        currency: get("currency"),
        impact: get("impact"),
        event: get("event"),
        actual: get("actual"),
        forecast: get("forecast"),
        previous: get("previous"),
        source: get("source"),
        source_url: get("source_url"),
        detail_url: get("detail_url"),
    }
}

impl CalendarRow {
    /// Render the fields in [`CSV_COLUMNS`] order.
    #[must_use]
    pub fn to_csv_fields(&self) -> Vec<String> {
        vec![
            self.date_time.clone(),
            self.currency_legacy.clone(),
            self.impact_legacy.clone(),
            self.event_legacy.clone(),
            self.actual_legacy.clone(),
            self.forecast_legacy.clone(),
            self.previous_legacy.clone(),
            self.detail.clone(),
            self.date.clone(),
            self.time.clone(),
            self.datetime_local.clone(),
            self.datetime_utc.clone(),
            self.currency.clone(),
            self.impact.clone(),
            self.event.clone(),
            self.actual.clone(),
            self.forecast.clone(),
            self.previous.clone(),
            self.source.clone(),
            self.source_url.clone(),
            self.detail_url.clone(),
        ]
    }

    /// Serialize to a JSON object in legacy-then-canonical key order.
    ///
    /// # Panics
    ///
    /// Panics only if `serde_json` cannot serialize a plain struct of strings,
    /// which is impossible in practice.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("CalendarRow serialization is infallible")
    }

    /// True when the row's date falls inside the inclusive range.
    #[must_use]
    pub fn in_range(&self, start: NaiveDate, end: NaiveDate) -> bool {
        NaiveDate::parse_from_str(&self.date, "%Y-%m-%d")
            .map(|date| start <= date && date <= end)
            .unwrap_or(false)
    }
}

/// Check whether an event falls in range using its zoned datetime.
#[must_use]
pub fn event_in_range(row: &CalendarRow, start: NaiveDate, end: NaiveDate, tz: Tz) -> bool {
    let parsed: Option<DateTime<Tz>> = parse_event_datetime(&row.datetime_local, tz, None, None);
    if let Some(dt) = parsed {
        let date = dt.date_naive();
        return start <= date && date <= end;
    }
    row.in_range(start, end)
}

/// Re-export for callers that only depend on the normalizer.
#[must_use]
pub fn ics_datetime(value: &str, tz: Tz) -> Option<DateTime<Tz>> {
    parse_ics_datetime(value, tz)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pairs: &[(&str, &str)]) -> RawEvent {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn normalizes_date_and_time() {
        let row = normalize_event(
            &raw(&[
                ("date", "2024-12-23"),
                ("time", "8:30am"),
                ("currency", "usd"),
                ("event", "CPI"),
                ("impact", "High"),
            ]),
            Tz::UTC,
            "fixture",
        );
        assert_eq!(row.date, "2024-12-23");
        assert_eq!(row.time, "08:30:00");
        assert_eq!(row.currency, "USD");
        assert_eq!(row.currency_legacy, "USD");
        assert_eq!(row.source, "fixture");
        assert_eq!(row.detail_url, "");
    }

    #[test]
    fn detail_url_falls_back_to_source_url() {
        let row = normalize_event(
            &raw(&[("date", "2024-12-23"), ("url", "https://example.test/a")]),
            Tz::UTC,
            "",
        );
        assert_eq!(row.source_url, "https://example.test/a");
        assert_eq!(row.detail_url, "https://example.test/a");
    }

    #[test]
    fn keeps_utc_form() {
        let row = normalize_event(
            &raw(&[("datetime", "2024-12-23T08:30:00+00:00")]),
            Tz::UTC,
            "",
        );
        assert_eq!(row.datetime_utc, "2024-12-23T08:30:00+00:00");
        assert_eq!(row.datetime_local, "2024-12-23T08:30:00+00:00");
    }

    #[test]
    fn invalid_datetime_keeps_raw_values() {
        let row = normalize_event(
            &raw(&[("date", "not-a-date"), ("datetime_local", "raw-local")]),
            Tz::UTC,
            "",
        );
        assert_eq!(row.datetime_local, "raw-local");
        assert_eq!(row.date, "not-a-date");
    }

    #[test]
    fn csv_field_count_matches_schema() {
        let row = normalize_event(&raw(&[("date", "2024-12-23")]), Tz::UTC, "");
        assert_eq!(row.to_csv_fields().len(), CSV_COLUMNS.len());
    }

    #[test]
    fn in_range_is_inclusive() {
        let row = normalize_event(&raw(&[("date", "2024-12-24")]), Tz::UTC, "");
        let start = NaiveDate::from_ymd_opt(2024, 12, 23).unwrap();
        let end = NaiveDate::from_ymd_opt(2024, 12, 24).unwrap();
        assert!(row.in_range(start, end));
        assert!(!row.in_range(end, start));
    }
}
