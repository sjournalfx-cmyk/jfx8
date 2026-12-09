//! Provider trait and shared fetch options.

use chrono::NaiveDate;

use crate::error::Result;
use crate::normalizer::CalendarRow;

/// Options passed to providers instead of the legacy `**kwargs` bag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FetchOptions {
    /// When true, saved-HTML pages are not filtered to the requested range.
    pub all_dates: bool,
}

/// Anything that can produce normalized calendar rows for a date range.
pub trait EconomicCalendarProvider {
    /// Fetch events in the inclusive `start..=end` range.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::CalendarError`] for network, I/O, validation,
    /// or provider-specific failures.
    fn fetch_events(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        tzname: &str,
        options: &FetchOptions,
    ) -> Result<Vec<CalendarRow>>;
}

pub(crate) fn filter_range(
    rows: Vec<CalendarRow>,
    start: NaiveDate,
    end: NaiveDate,
) -> Vec<CalendarRow> {
    rows.into_iter()
        .filter(|row| row.in_range(start, end))
        .collect()
}
