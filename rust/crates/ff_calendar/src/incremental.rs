//! Incremental scrape/merge pipeline.
//!
//! Ports `scripts/forexfactory/incremental.py`. The provider is injected as a
//! trait object, which makes the pipeline fully offline-testable.

use std::collections::HashSet;
use std::path::Path;

use chrono::NaiveDate;

use crate::csv_util::{ensure_csv_header, merge_new_data, read_existing_data, write_data_to_csv};
use crate::error::Result;
use crate::normalizer::CalendarRow;
use crate::providers::base::{EconomicCalendarProvider, FetchOptions};

/// Configuration for one incremental scrape.
#[derive(Clone, Copy, Debug)]
pub struct ScrapeConfig<'a> {
    /// Destination CSV cache.
    pub output_csv: &'a Path,
    /// IANA timezone name.
    pub tzname: &'a str,
    /// Compatibility flag; currently only recorded by the provider.
    pub scrape_details: bool,
    /// Lowercased impact filters (`high`, `medium`, `low`).
    pub impact_filter: Option<&'a [String]>,
    /// Currency codes to keep (case-insensitive).
    pub keep_currencies: Option<&'a [String]>,
    /// Forwarded to saved-HTML providers.
    pub all_dates: bool,
}

/// Result of an incremental scrape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrapeOutcome {
    /// Number of provider rows returned.
    pub provider_rows: usize,
    /// Number of rows added to the cache.
    pub added: usize,
}

fn keep_impact(row: &CalendarRow, filters: Option<&[String]>) -> bool {
    match filters {
        None => true,
        Some(filters) => {
            let impact = row.impact.to_lowercase();
            filters
                .iter()
                .any(|filter| impact.contains(&filter.to_lowercase()))
        }
    }
}

fn keep_currency(row: &CalendarRow, keep: Option<&[String]>) -> bool {
    match keep {
        None => true,
        Some(codes) => {
            let allowed: HashSet<String> = codes.iter().map(|code| code.to_uppercase()).collect();
            allowed.contains(&row.currency.to_uppercase())
        }
    }
}

/// Fetch `start..=end`, filter, merge into the CSV cache, and write atomically.
pub fn scrape_incremental(
    provider: &dyn EconomicCalendarProvider,
    start: NaiveDate,
    end: NaiveDate,
    config: &ScrapeConfig<'_>,
) -> Result<ScrapeOutcome> {
    ensure_csv_header(config.output_csv)?;
    let existing = read_existing_data(config.output_csv)?;
    let existing_len = existing.len();
    let options = FetchOptions {
        all_dates: config.all_dates,
    };
    let events = provider.fetch_events(start, end, config.tzname, &options)?;
    let provider_rows = events.len();
    if events.is_empty() {
        write_data_to_csv(existing, config.output_csv)?;
        return Ok(ScrapeOutcome {
            provider_rows,
            added: 0,
        });
    }
    let filtered = events
        .into_iter()
        .filter(|row| keep_impact(row, config.impact_filter))
        .filter(|row| keep_currency(row, config.keep_currencies))
        .collect::<Vec<_>>();
    let merged = merge_new_data(existing, filtered);
    let added = merged.len().saturating_sub(existing_len);
    write_data_to_csv(merged, config.output_csv)?;
    Ok(ScrapeOutcome {
        provider_rows,
        added,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Result;
    use crate::normalizer::{normalize_event, RawEvent};

    struct FakeProvider {
        rows: Vec<CalendarRow>,
    }

    impl EconomicCalendarProvider for FakeProvider {
        fn fetch_events(
            &self,
            _start: NaiveDate,
            _end: NaiveDate,
            _tzname: &str,
            _options: &FetchOptions,
        ) -> Result<Vec<CalendarRow>> {
            Ok(self.rows.clone())
        }
    }

    fn row(currency: &str, impact: &str) -> CalendarRow {
        let mut raw = RawEvent::new();
        raw.insert("date".into(), "2024-12-23".into());
        raw.insert("currency".into(), currency.into());
        raw.insert("impact".into(), impact.into());
        raw.insert("event".into(), "CPI".into());
        normalize_event(&raw, chrono_tz::Tz::UTC, "fake")
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ff-incremental-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("cache.csv")
    }

    #[test]
    fn writes_rows_when_cache_is_new() {
        let path = scratch("new");
        let provider = FakeProvider {
            rows: vec![row("USD", "High")],
        };
        let config = ScrapeConfig {
            output_csv: &path,
            tzname: "UTC",
            scrape_details: false,
            impact_filter: None,
            keep_currencies: None,
            all_dates: false,
        };
        let outcome = scrape_incremental(
            &provider,
            NaiveDate::from_ymd_opt(2024, 12, 23).unwrap(),
            NaiveDate::from_ymd_opt(2024, 12, 24).unwrap(),
            &config,
        )
        .unwrap();
        assert_eq!(outcome.added, 1);
        assert!(read_existing_data(&path).unwrap()[0].event == "CPI");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn applies_impact_and_currency_filters() {
        let path = scratch("filters");
        let provider = FakeProvider {
            rows: vec![row("USD", "High"), row("EUR", "Low")],
        };
        let impacts = vec!["high".to_string()];
        let currencies = vec!["usd".to_string()];
        let config = ScrapeConfig {
            output_csv: &path,
            tzname: "UTC",
            scrape_details: false,
            impact_filter: Some(&impacts),
            keep_currencies: Some(&currencies),
            all_dates: false,
        };
        let outcome = scrape_incremental(
            &provider,
            NaiveDate::from_ymd_opt(2024, 12, 23).unwrap(),
            NaiveDate::from_ymd_opt(2024, 12, 24).unwrap(),
            &config,
        )
        .unwrap();
        assert_eq!(outcome.added, 1);
        assert_eq!(read_existing_data(&path).unwrap()[0].currency, "USD");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
