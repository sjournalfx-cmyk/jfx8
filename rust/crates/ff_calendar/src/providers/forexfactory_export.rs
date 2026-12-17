//! Live provider that discovers and parses a ForexFactory export file.

use std::path::Path;
use std::time::Duration;

use chrono::NaiveDate;

use crate::date_logic::week_token;
use crate::error::{ProviderError, Result};
use crate::export_parse::{parse_export, ExportFormat};
use crate::http::{
    classify_http_calendar, discover_export_links, dump_http_debug, fetch_url, HttpResult,
};
use crate::normalizer::{normalize_events, CalendarRow};
use crate::providers::base::{EconomicCalendarProvider, FetchOptions};
use crate::timezone;

/// Discovers `ff_calendar*.<format>` links and normalizes the export.
#[derive(Clone, Debug)]
pub struct ForexFactoryExportProvider {
    format: ExportFormat,
    debug: bool,
    timeout_secs: u64,
}

impl ForexFactoryExportProvider {
    /// Create a provider for one export format.
    #[must_use]
    pub fn new(format: ExportFormat, debug: bool, timeout_secs: u64) -> Self {
        Self {
            format,
            debug,
            timeout_secs,
        }
    }

    fn select_link(&self, links: &[String]) -> Option<String> {
        let suffix = self.format.suffix();
        links
            .iter()
            .find(|link| {
                let lowered = link.to_lowercase();
                lowered.contains(&suffix) && lowered.contains("ff_calendar")
            })
            .cloned()
    }

    fn maybe_dump(&self, result: &HttpResult, reason: &str, date: NaiveDate, links: &[String]) {
        if !self.debug {
            return;
        }
        let name = format!("http_calendar_{}", date.format("%Y-%m-%d"));
        let _ = dump_http_debug(result, reason, &name, links, Path::new("debug"));
    }
}

impl EconomicCalendarProvider for ForexFactoryExportProvider {
    fn fetch_events(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        tzname: &str,
        _options: &FetchOptions,
    ) -> Result<Vec<CalendarRow>> {
        let tz = timezone::resolve(tzname)?;
        let calendar_url = format!(
            "https://www.forexfactory.com/calendar?week={}",
            week_token(start)
        );
        let page = fetch_url(&calendar_url, Duration::from_secs(self.timeout_secs))?;
        let links = discover_export_links(&page.text, &page.final_url);
        if let Some(issue) = classify_http_calendar(&page) {
            self.maybe_dump(&page, issue, start, &links);
            return Err(ProviderError::new(
                issue,
                format!("ForexFactory export discovery returned {issue}."),
            )
            .into());
        }
        let Some(export_url) = self.select_link(&links) else {
            self.maybe_dump(&page, "export_links_not_found", start, &links);
            return Err(ProviderError::new(
                "export_links_not_found",
                format!(
                    "No {} export link was found on {calendar_url}.",
                    self.format.as_str().to_uppercase()
                ),
            )
            .into());
        };
        let result = fetch_url(&export_url, Duration::from_secs(self.timeout_secs))?;
        if result.status_code >= 400 {
            return Err(ProviderError::new(
                "export_endpoint_blocked",
                format!(
                    "Export endpoint returned HTTP {}: {export_url}",
                    result.status_code
                ),
            )
            .into());
        }
        let raw_events = parse_export(self.format, &result.text, tz)?;
        let events = normalize_events(&raw_events, tz, "forexfactory-export");
        let filtered = events
            .into_iter()
            .filter(|event| !event.date.is_empty() && event.in_range(start, end))
            .collect::<Vec<_>>();
        if !raw_events.is_empty()
            && filtered.is_empty()
            && links
                .iter()
                .any(|link| link.contains("ff_calendar_thisweek"))
        {
            let mut dates = raw_events
                .iter()
                .filter_map(|event| event.get("date").cloned())
                .filter(|date| !date.is_empty())
                .collect::<Vec<_>>();
            dates.sort();
            dates.dedup();
            let sample = dates.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            return Err(ProviderError::new(
                "historical_export_not_supported",
                format!(
                    "Discovered export links are ff_calendar_thisweek files and did not contain the requested date range. Available export dates include: {sample} ..."
                ),
            )
            .into());
        }
        Ok(filtered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_matching_suffix() {
        let provider = ForexFactoryExportProvider::new(ExportFormat::Json, false, 30);
        let links = vec![
            "https://x/ff_calendar_thisweek.csv".to_string(),
            "https://x/ff_calendar_thisweek.json".to_string(),
        ];
        assert_eq!(
            provider.select_link(&links).as_deref(),
            Some("https://x/ff_calendar_thisweek.json")
        );
    }

    #[test]
    fn ignores_non_calendar_links() {
        let provider = ForexFactoryExportProvider::new(ExportFormat::Ics, false, 30);
        let links = vec!["https://x/other.ics".to_string()];
        assert!(provider.select_link(&links).is_none());
    }
}
