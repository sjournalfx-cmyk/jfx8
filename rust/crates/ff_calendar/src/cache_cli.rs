//! Cache-backed JSON calendar runner (`get_forexfactory_calendar.py`).
//!
//! Prints the same JSON envelope as the Python script: `{"data": [...],
//! "source": ...}` with a 30-minute TTL cache and a stale-cache fallback.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Duration as ChronoDuration;
use serde_json::{json, Value};

use crate::cli_util::parse_cli_date;
use crate::csv_util::read_records;
use crate::error::Result;
use crate::normalizer::CalendarRow;
use crate::providers::base::{EconomicCalendarProvider, FetchOptions};
use crate::providers::html::ForexFactoryHtmlProvider;
use crate::providers::saved_html::SavedHtmlProvider;
use crate::timezone;

/// Cache TTL in seconds (30 minutes, matching the legacy script).
pub const CACHE_TTL_SECONDS: u64 = 30 * 60;

/// Options for [`run`].
#[derive(Clone, Debug)]
pub struct CacheOptions {
    /// Optional `--start`.
    pub start: Option<String>,
    /// Optional `--end`.
    pub end: Option<String>,
    /// IANA timezone.
    pub tzname: String,
    /// Ignore a fresh cache.
    pub force_refresh: bool,
    /// Cache file path.
    pub cache_path: PathBuf,
    /// Optional saved HTML input (offline extension).
    pub input: Option<PathBuf>,
    /// Enable provider debug dumps.
    pub debug: bool,
}

fn fresh(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .map(|age| age < Duration::from_secs(CACHE_TTL_SECONDS))
        .unwrap_or(false)
}

fn read_cache(path: &Path) -> Option<Vec<Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("data")?.as_array().cloned()
}

fn filter_events(data: &[Value], start: &str, end: &str) -> Vec<Value> {
    data.iter()
        .filter(|event| {
            let date = event.get("date").and_then(Value::as_str).unwrap_or("");
            start <= date && date <= end
        })
        .cloned()
        .collect()
}

fn write_cache(path: &Path, data: &[Value]) -> Result<()> {
    let payload = json!({
        "data": data,
        "source": "ForexFactory",
        "timestamp": SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_secs_f64()),
    });
    std::fs::write(path, serde_json::to_string(&payload)?)?;
    Ok(())
}

fn to_values(rows: &[CalendarRow]) -> Vec<Value> {
    rows.iter().map(CalendarRow::to_json).collect()
}

fn build_provider(options: &CacheOptions) -> Box<dyn EconomicCalendarProvider> {
    match &options.input {
        Some(path) => Box::new(SavedHtmlProvider::new(path.clone(), options.debug)),
        None => Box::new(ForexFactoryHtmlProvider::new(options.debug, 20)),
    }
}

/// Execute the cache CLI, returning the process exit code.
///
/// # Errors
///
/// Returns errors only for invalid CLI dates/timezones; fetch failures are
/// handled internally with a stale-cache fallback or a JSON error envelope.
pub fn run(options: &CacheOptions) -> Result<i32> {
    let tz = timezone::resolve(&options.tzname)?;
    let now = timezone::now_in(tz).date_naive();
    let start_date = match options.start.as_deref() {
        Some(value) => parse_cli_date(value)?,
        None => now - ChronoDuration::days(1),
    };
    let end_date = match options.end.as_deref() {
        Some(value) => parse_cli_date(value)?,
        None => now + ChronoDuration::days(7),
    };
    let start_str = start_date.format("%Y-%m-%d").to_string();
    let end_str = end_date.format("%Y-%m-%d").to_string();

    if !options.force_refresh && fresh(&options.cache_path) {
        if let Some(data) = read_cache(&options.cache_path) {
            let filtered = filter_events(&data, &start_str, &end_str);
            println!(
                "{}",
                json!({"data": filtered, "source": "ForexFactory (Cached)"})
            );
            return Ok(0);
        }
    }

    let all_dates = options.input.is_some() && options.start.is_none() && options.end.is_none();
    let provider = build_provider(options);
    let fetched = provider.fetch_events(
        start_date,
        end_date,
        &options.tzname,
        &FetchOptions { all_dates },
    );
    match fetched {
        Ok(rows) => {
            let values = to_values(&rows);
            if let Err(error) = write_cache(&options.cache_path, &values) {
                eprintln!("warning: could not write cache: {error}");
            }
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |elapsed| elapsed.as_secs_f64());
            println!(
                "{}",
                json!({"data": values, "source": "ForexFactory", "timestamp": timestamp})
            );
            Ok(0)
        }
        Err(error) => {
            if let Some(data) = read_cache(&options.cache_path) {
                let filtered = filter_events(&data, &start_str, &end_str);
                println!(
                    "{}",
                    json!({"data": filtered, "source": "ForexFactory (Stale Cache)", "warning": error.to_string()})
                );
                return Ok(0);
            }
            eprintln!("{}", json!({"error": error.to_string(), "data": []}));
            Ok(1)
        }
    }
}

/// Read a cache file into generic records for validation.
///
/// # Errors
///
/// Returns a CSV/IO error when the file cannot be read.
pub fn cache_records(path: &Path) -> Result<Vec<std::collections::BTreeMap<String, String>>> {
    read_records(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_by_lexicographic_date() {
        let data = vec![
            json!({"date": "2024-12-22", "event": "old"}),
            json!({"date": "2024-12-23", "event": "keep"}),
            json!({"date": "2024-12-25", "event": "late"}),
        ];
        let filtered = filter_events(&data, "2024-12-23", "2024-12-24");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0]["event"], "keep");
    }

    #[test]
    fn reads_and_writes_roundtrip() {
        let path = std::env::temp_dir().join(format!("ff-cache-test-{}.json", std::process::id()));
        let data = vec![json!({"date": "2024-12-23", "event": "CPI"})];
        write_cache(&path, &data).unwrap();
        assert_eq!(read_cache(&path).unwrap(), data);
        assert!(fresh(&path));
        let _ = std::fs::remove_file(path);
    }
}
