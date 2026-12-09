//! Offline provider backed by a saved ForexFactory HTML file.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::error::{CalendarError, ProviderError, Result};
use crate::html_parser::parse_calendar_html;
use crate::http::calendar_rows_present;
use crate::normalizer::CalendarRow;
use crate::page_detection::{detect_page_issue, normalize_text};
use crate::providers::base::{filter_range, EconomicCalendarProvider, FetchOptions};
use crate::timezone;

/// Reads a calendar page from disk; never touches the network.
#[derive(Clone, Debug)]
pub struct SavedHtmlProvider {
    input_path: PathBuf,
    debug: bool,
}

impl SavedHtmlProvider {
    /// Create a provider for `input_path`.
    #[must_use]
    pub fn new(input_path: impl Into<PathBuf>, debug: bool) -> Self {
        Self {
            input_path: input_path.into(),
            debug,
        }
    }

    /// Path this provider reads.
    #[must_use]
    pub fn input_path(&self) -> &Path {
        &self.input_path
    }

    /// Whether debug logging is enabled.
    #[must_use]
    pub fn debug(&self) -> bool {
        self.debug
    }
}

impl EconomicCalendarProvider for SavedHtmlProvider {
    fn fetch_events(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        tzname: &str,
        options: &FetchOptions,
    ) -> Result<Vec<CalendarRow>> {
        let tz = timezone::resolve(tzname)?;
        if !self.input_path.exists() {
            return Err(ProviderError::new(
                "input_not_found",
                format!(
                    "Saved HTML file does not exist: {}",
                    self.input_path.display()
                ),
            )
            .into());
        }
        let html = std::fs::read_to_string(&self.input_path)
            .map_err(|error| CalendarError::msg(format!("could not read saved HTML: {error}")))?;
        if let Some(issue) = detect_page_issue("", &normalize_text(&html), &html) {
            return Err(ProviderError::new(
                issue,
                format!(
                    "Saved HTML appears to be a {issue} page, not a ForexFactory calendar page."
                ),
            )
            .into());
        }
        if !calendar_rows_present(&html) {
            return Err(ProviderError::new(
                "calendar_selector_missing",
                "Saved HTML does not contain ForexFactory calendar rows.",
            )
            .into());
        }
        let events = parse_calendar_html(&html, "https://www.forexfactory.com/calendar", start, tz);
        if options.all_dates {
            Ok(events)
        } else {
            Ok(filter_range(events, start, end))
        }
    }
}
