//! Small CLI parsing helpers shared by the binary and cache runner.

use chrono::NaiveDate;

use crate::error::{CalendarError, Result};

/// Parse `YYYY-MM-DD` or an ISO datetime whose first ten characters are a date.
///
/// This mirrors `datetime.fromisoformat(...).date()` for the values the CLI
/// accepts, while producing a clean error instead of a traceback.
pub fn parse_cli_date(value: &str) -> Result<NaiveDate> {
    let trimmed = value.trim();
    let date_part = trimmed.get(..10).unwrap_or(trimmed);
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d")
        .map_err(|_| CalendarError::InvalidDateTime(value.to_string()))
}

/// Split a comma-separated impact filter into lowercased terms.
#[must_use]
pub fn parse_impact_filter(value: &str) -> Option<Vec<String>> {
    let filters = value
        .split(',')
        .map(|term| term.trim().to_lowercase())
        .filter(|term| !term.is_empty())
        .collect::<Vec<_>>();
    if filters.is_empty() {
        None
    } else {
        Some(filters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_date_and_datetime() {
        let expected = NaiveDate::from_ymd_opt(2024, 12, 23).unwrap();
        assert_eq!(parse_cli_date("2024-12-23").unwrap(), expected);
        assert_eq!(parse_cli_date("2024-12-23T10:00:00").unwrap(), expected);
    }

    #[test]
    fn rejects_bad_dates() {
        assert!(parse_cli_date("2024-13-99").is_err());
    }

    #[test]
    fn parses_impact_terms() {
        assert_eq!(
            parse_impact_filter("High, medium ,,"),
            Some(vec!["high".to_string(), "medium".to_string()])
        );
        assert_eq!(parse_impact_filter("   "), None);
    }
}
