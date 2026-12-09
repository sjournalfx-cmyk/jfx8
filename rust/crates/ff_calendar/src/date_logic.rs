//! ForexFactory URL parameter builders.
//!
//! These are direct ports of `scripts/forexfactory/date_logic.py` and produce
//! the same lowercase month abbreviations used by the legacy scraper.

use chrono::{Datelike, NaiveDate};

/// Build a partial-range parameter such as `range=dec20.2024-dec30.2024`.
///
/// # Examples
///
/// ```
/// use chrono::NaiveDate;
/// use ff_calendar::date_logic::build_url_for_partial_range;
///
/// let start = NaiveDate::from_ymd_opt(2024, 12, 20).unwrap();
/// let end = NaiveDate::from_ymd_opt(2024, 12, 30).unwrap();
/// assert_eq!(
///     build_url_for_partial_range(start, end),
///     "range=dec20.2024-dec30.2024"
/// );
/// ```
#[must_use]
pub fn build_url_for_partial_range(start: NaiveDate, end: NaiveDate) -> String {
    format!("range={}-{}", ff_date(start), ff_date(end))
}

/// Build a full-month parameter such as `month=jan.2025`.
///
/// # Panics
///
/// Panics only if `month` is outside `1..=12`, which the CLI never supplies.
#[must_use]
pub fn build_url_for_full_month(year: i32, month: u32) -> String {
    let date = NaiveDate::from_ymd_opt(year, month, 1)
        .expect("month must be within 1..=12 for a calendar URL");
    format!("month={}.{:04}", month_name(date.month()), year)
}

fn ff_date(date: NaiveDate) -> String {
    format!(
        "{}{:02}.{:04}",
        month_name(date.month()),
        date.day(),
        date.year()
    )
}

fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    NAMES[(month.saturating_sub(1) as usize) % 12]
}

/// Lowercase `%b%d.%Y` token used by the live HTML provider (`dec20.2024`).
#[must_use]
pub fn week_token(date: NaiveDate) -> String {
    ff_date(date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_month_is_lowercase() {
        assert_eq!(build_url_for_full_month(2025, 1), "month=jan.2025");
    }

    #[test]
    fn single_digit_day_is_padded() {
        let d = NaiveDate::from_ymd_opt(2025, 3, 5).unwrap();
        assert_eq!(week_token(d), "mar05.2025");
    }

    #[test]
    fn range_uses_both_dates() {
        let d = NaiveDate::from_ymd_opt(2025, 6, 1).unwrap();
        assert_eq!(
            build_url_for_partial_range(d, d),
            "range=jun01.2025-jun01.2025"
        );
    }
}
