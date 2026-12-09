//! Live HTML provider that walks Monday-aligned weeks.

use std::path::Path;
use std::time::Duration;

use chrono::NaiveDate;

use crate::date_logic::week_token;
use crate::error::{ProviderError, Result};
use crate::html_parser::{iter_weeks, parse_calendar_html};
use crate::http::{
    calendar_rows_present, classify_http_calendar, discover_export_links, dump_http_debug,
    fetch_url,
};
use crate::normalizer::CalendarRow;
use crate::providers::base::{filter_range, EconomicCalendarProvider, FetchOptions};
use crate::timezone;

/// Fetches `https://www.forexfactory.com/calendar?week=...` for each week.
#[derive(Clone, Debug)]
pub struct ForexFactoryHtmlProvider {
    debug: bool,
    timeout_secs: u64,
}

impl ForexFactoryHtmlProvider {
    /// Create a provider with a request timeout in seconds.
    #[must_use]
    pub fn new(debug: bool, timeout_secs: u64) -> Self {
        Self {
            debug,
            timeout_secs,
        }
    }

    fn maybe_dump(&self, result: &crate::http::HttpResult, reason: &str, week: NaiveDate) {
        if !self.debug {
            return;
        }
        let name = format!("http_calendar_{}", week.format("%Y-%m-%d"));
        let links = discover_export_links(&result.text, &result.final_url);
        let _ = dump_http_debug(result, reason, &name, &links, Path::new("debug"));
    }
}

impl EconomicCalendarProvider for ForexFactoryHtmlProvider {
    fn fetch_events(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        tzname: &str,
        _options: &FetchOptions,
    ) -> Result<Vec<CalendarRow>> {
        let tz = timezone::resolve(tzname)?;
        let mut events = Vec::new();
        for week in iter_weeks(start, end) {
            let url = format!(
                "https://www.forexfactory.com/calendar?week={}",
                week_token(week)
            );
            let result = fetch_url(&url, Duration::from_secs(self.timeout_secs))?;
            if let Some(issue) = classify_http_calendar(&result) {
                self.maybe_dump(&result, issue, week);
                return Err(ProviderError::new(
                    issue,
                    format!("ForexFactory HTML fetch returned {issue} for {url}."),
                )
                .into());
            }
            if !calendar_rows_present(&result.text) {
                self.maybe_dump(&result, "calendar_selector_missing", week);
                return Err(ProviderError::new(
                    "calendar_selector_missing",
                    format!("Calendar rows were not found in fetched HTML for {url}."),
                )
                .into());
            }
            events.extend(parse_calendar_html(
                &result.text,
                &result.final_url,
                week,
                tz,
            ));
        }
        events.retain(|event| !event.datetime_local.is_empty());
        Ok(filter_range(events, start, end))
    }
}
