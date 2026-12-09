//! Datetime parsing helpers.
//!
//! The legacy code delegated to `dateutil.parser`, whose fuzzy grammar is far
//! larger than any calendar feed needs. This module intentionally supports the
//! formats actually produced by ForexFactory HTML/ICS/export feeds plus the
//! ISO-8601 subset accepted by `datetime.fromisoformat`. Unsupported exotic
//! formats return [`None`] instead of guessing.

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;

fn cleaned(value: &str) -> String {
    value.trim().to_string()
}

/// Uppercase a trailing `am`/`pm` marker so `%p` parsing is deterministic.
fn normalize_ampm(input: &str) -> String {
    let mut chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    if len >= 2 {
        let tail: String = chars[len - 2..].iter().collect::<String>().to_lowercase();
        if tail == "am" || tail == "pm" {
            chars[len - 2] = tail.chars().next().unwrap_or('a').to_ascii_uppercase();
            chars[len - 1] = 'M';
        }
    }
    chars.into_iter().collect()
}

fn attach(naive: NaiveDateTime, tz: Tz) -> Option<DateTime<Tz>> {
    tz.from_local_datetime(&naive).earliest()
}

/// Parse an event datetime, optionally composed from separate date and time
/// cells.
///
/// Mirrors `parse_event_datetime(value, tzname, date_value, time_value)`:
/// a non-empty `value` wins, otherwise `date_value` plus `time_value`
/// (defaulting to `12:00am`) is combined. Naive input is interpreted in `tz`;
/// aware input is converted into `tz`.
#[must_use]
pub fn parse_event_datetime(
    value: &str,
    tz: Tz,
    date_value: Option<&str>,
    time_value: Option<&str>,
) -> Option<DateTime<Tz>> {
    let text = cleaned(value);
    let combined;
    let input = if !text.is_empty() {
        text.as_str()
    } else {
        let date = date_value.map(cleaned).unwrap_or_default();
        if date.is_empty() {
            return None;
        }
        let time = time_value
            .map(cleaned)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "12:00am".to_string());
        combined = format!("{date} {time}");
        combined.as_str()
    };
    parse_any(input, tz)
}

fn parse_any(input: &str, tz: Tz) -> Option<DateTime<Tz>> {
    let text = cleaned(input);
    if text.is_empty() {
        return None;
    }
    let upper = normalize_ampm(&text);

    if let Ok(dt) = DateTime::parse_from_rfc3339(&text) {
        return Some(dt.with_timezone(&tz));
    }
    for fmt in ["%Y-%m-%d %H:%M:%S%:z", "%Y-%m-%d %H:%M:%S%.f%:z"] {
        if let Ok(dt) = DateTime::parse_from_str(&text, fmt) {
            return Some(dt.with_timezone(&tz));
        }
    }

    const DATETIME_FORMATS: &[&str] = &[
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %I:%M:%S %p",
        "%Y-%m-%d %I:%M%p",
        "%Y-%m-%d %I:%M %p",
        "%Y-%m-%d %I%p",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %H:%M",
        "%m/%d/%Y %I:%M%p",
        "%m/%d/%Y %I:%M %p",
        "%m/%d/%y %H:%M",
        "%m/%d/%y %I:%M%p",
        "%B %d, %Y %I:%M%p",
        "%b %d, %Y %I:%M%p",
        "%B %d %Y %I:%M%p",
        "%b %d %Y %I:%M%p",
    ];
    for candidate in [&text, &upper] {
        for fmt in DATETIME_FORMATS {
            if let Ok(naive) = NaiveDateTime::parse_from_str(candidate, fmt) {
                return attach(naive, tz);
            }
        }
    }

    const DATE_FORMATS: &[&str] = &[
        "%Y-%m-%d",
        "%m/%d/%Y",
        "%m/%d/%y",
        "%B %d, %Y",
        "%b %d, %Y",
        "%b %d %Y",
    ];
    for candidate in [&text, &upper] {
        for fmt in DATE_FORMATS {
            if let Ok(date) = NaiveDate::parse_from_str(candidate, fmt) {
                return attach(NaiveDateTime::new(date, NaiveTime::MIN), tz);
            }
        }
    }
    None
}

/// Parse an ICS datetime (`20241223T083000Z`, local `20241223T083000`, or RFC 2822).
#[must_use]
pub fn parse_ics_datetime(value: &str, tz: Tz) -> Option<DateTime<Tz>> {
    let text = cleaned(value);
    if text.is_empty() {
        return None;
    }
    if let Some(stripped) = text.strip_suffix('Z') {
        if let Ok(naive) = NaiveDateTime::parse_from_str(stripped, "%Y%m%dT%H%M%S") {
            return Some(Utc.from_utc_datetime(&naive).with_timezone(&tz));
        }
        return None;
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(&text, "%Y%m%dT%H%M%S") {
        return attach(naive, tz);
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(&text) {
        return Some(dt.with_timezone(&tz));
    }
    None
}

/// Format a zoned datetime like Python's `datetime.isoformat()`.
#[must_use]
pub fn isoformat(dt: &DateTime<Tz>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::AutoSi, false)
}

/// Format the UTC projection like Python's `astimezone(timezone.utc).isoformat()`.
#[must_use]
pub fn isoformat_utc(dt: &DateTime<Tz>) -> String {
    dt.with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::AutoSi, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Asia::Tehran;

    #[test]
    fn parses_iso_with_offset() {
        let dt = parse_event_datetime("2024-12-23T08:30:00+00:00", Tz::UTC, None, None).unwrap();
        assert_eq!(
            dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2024-12-23 08:30:00"
        );
    }

    #[test]
    fn parses_date_plus_ampm() {
        let dt = parse_event_datetime("", Tz::UTC, Some("2024-12-23"), Some("8:30am")).unwrap();
        assert_eq!(dt.format("%H:%M:%S").to_string(), "08:30:00");
    }

    #[test]
    fn defaults_missing_time_to_noon_am() {
        let dt = parse_event_datetime("", Tz::UTC, Some("2024-12-23"), None).unwrap();
        assert_eq!(dt.format("%H:%M:%S").to_string(), "00:00:00");
    }

    #[test]
    fn converts_aware_input_into_requested_zone() {
        let dt = parse_event_datetime("2024-12-23T08:30:00+00:00", Tehran, None, None).unwrap();
        assert_eq!(dt.format("%H:%M").to_string(), "12:00");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_event_datetime("not a date", Tz::UTC, None, None).is_none());
        assert!(parse_event_datetime("", Tz::UTC, None, None).is_none());
    }

    #[test]
    fn parses_utc_ics() {
        let dt = parse_ics_datetime("20241223T083000Z", Tz::UTC).unwrap();
        assert_eq!(dt.format("%H:%M").to_string(), "08:30");
    }

    #[test]
    fn parses_local_ics() {
        let dt = parse_ics_datetime("20241223T083000", Tz::UTC).unwrap();
        assert_eq!(dt.format("%H:%M").to_string(), "08:30");
    }

    #[test]
    fn isoformat_utc_uses_plus_zero() {
        let dt = parse_event_datetime("2024-12-23T08:30:00+00:00", Tz::UTC, None, None).unwrap();
        assert_eq!(isoformat_utc(&dt), "2024-12-23T08:30:00+00:00");
    }
}
