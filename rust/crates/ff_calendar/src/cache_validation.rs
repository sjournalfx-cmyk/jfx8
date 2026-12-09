//! Cache validation report.
//!
//! Ports `scripts/forexfactory/cache_validation.py`, fixing the legacy
//! `legacy_rows_in_range` bug by actually counting `schema_source == "legacy"`
//! rows instead of reusing the missing-source count.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::NaiveDate;
use chrono_tz::Tz;

use crate::csv_util::read_records;
use crate::error::Result;
use crate::normalizer::{
    normalize_event, CalendarRow, RawEvent, LEGACY_COLUMNS, NORMALIZED_COLUMNS,
};

/// Additional canonical columns only used by validation.
pub const EXTRA_CANONICAL_COLUMNS: [&str; 1] = ["detail"];

/// All canonical columns considered by the validator.
pub fn canonical_columns() -> Vec<&'static str> {
    let mut columns = NORMALIZED_COLUMNS.to_vec();
    columns.extend_from_slice(&EXTRA_CANONICAL_COLUMNS);
    columns
}

/// A canonicalized cache row plus schema provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedRow {
    /// Normalized event.
    pub row: CalendarRow,
    /// `"legacy"`, `"canonical"`, or `"unknown"`.
    pub schema_source: String,
    /// Whether `source` is non-empty.
    pub has_source: bool,
    /// Whether any legacy column had a value.
    pub has_legacy_fields: bool,
    /// Whether any canonical column had a value.
    pub has_canonical_fields: bool,
    /// First raw datetime-like value seen.
    pub raw_datetime: String,
}

/// One duplicate sample row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateSample {
    /// Local datetime.
    pub datetime_local: String,
    /// Currency.
    pub currency: String,
    /// Event title.
    pub event: String,
    /// Source label.
    pub source: String,
    /// Schema provenance.
    pub schema_source: String,
}

/// Aggregate validation report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ValidationReport {
    /// Total normalized rows.
    pub total_rows: usize,
    /// Rows with a non-empty `datetime_local`.
    pub valid_datetime_rows: usize,
    /// Rows without a datetime.
    pub missing_datetime_rows: usize,
    /// Earliest parsed date.
    pub min_date: Option<String>,
    /// Latest parsed date.
    pub max_date: Option<String>,
    /// Rows inside the requested range.
    pub range_rows: usize,
    /// Earliest date inside the range.
    pub range_min_date: Option<String>,
    /// Latest date inside the range.
    pub range_max_date: Option<String>,
    /// Number of duplicate key groups in range.
    pub range_duplicate_groups: usize,
    /// Number of duplicated rows (including first occurrence).
    pub range_duplicated_rows_including_first: usize,
    /// Source counts in range.
    pub source_counts: Vec<(String, usize)>,
    /// Currency counts in range.
    pub currency_counts: Vec<(String, usize)>,
    /// Impact counts in range.
    pub impact_counts: Vec<(String, usize)>,
    /// Rows with an empty source.
    pub missing_source_rows: usize,
    /// Rows written with the legacy schema inside the range.
    pub legacy_rows_in_range: usize,
    /// Rows missing any key field.
    pub missing_key_fields_rows: usize,
    /// Up to ten duplicate samples.
    pub duplicate_samples: Vec<DuplicateSample>,
}

fn clean(value: Option<&String>) -> String {
    value.map_or_else(String::new, |text| text.trim().to_string())
}

fn any_value(map: &RawEvent, columns: &[&str]) -> bool {
    columns
        .iter()
        .any(|column| !clean(map.get(*column)).is_empty())
}

/// Read a cache file into generic records.
pub fn read_cache(path: &Path) -> Result<Vec<BTreeMap<String, String>>> {
    read_records(path)
}

/// Canonicalize arbitrary cache records.
#[must_use]
pub fn canonicalize_cache_frame(records: &[BTreeMap<String, String>], tz: Tz) -> Vec<ValidatedRow> {
    let canonical = canonical_columns();
    records
        .iter()
        .map(|record| {
            let raw_legacy = any_value(record, &LEGACY_COLUMNS);
            let raw_canonical = any_value(record, &canonical);
            let schema_source = if raw_legacy && !raw_canonical {
                "legacy"
            } else if raw_canonical {
                "canonical"
            } else {
                "unknown"
            };
            let default_source = record.get("source").cloned().unwrap_or_default();
            let row = normalize_event(record, tz, &default_source);
            let raw_datetime = ["DateTime", "datetime_local", "datetime_utc"]
                .iter()
                .find_map(|key| record.get(*key).filter(|value| !value.trim().is_empty()))
                .cloned()
                .unwrap_or_default();
            ValidatedRow {
                has_source: !row.source.trim().is_empty(),
                row,
                schema_source: schema_source.to_string(),
                has_legacy_fields: raw_legacy,
                has_canonical_fields: raw_canonical,
                raw_datetime,
            }
        })
        .collect()
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok()
}

fn counts(values: impl Iterator<Item = String>) -> Vec<(String, usize)> {
    let mut map: BTreeMap<String, usize> = BTreeMap::new();
    for value in values {
        let key = if value.trim().is_empty() {
            "<NA>".to_string()
        } else {
            value.trim().to_string()
        };
        *map.entry(key).or_default() += 1;
    }
    let mut pairs = map.into_iter().collect::<Vec<_>>();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs
}

fn key_of(row: &CalendarRow) -> String {
    format!(
        "{}|{}|{}",
        row.datetime_local.trim(),
        row.currency.trim().to_uppercase(),
        row.event.trim()
    )
}

/// Validate a set of cache records against an inclusive date range.
#[must_use]
pub fn validate_cache_frame(
    records: &[BTreeMap<String, String>],
    start: NaiveDate,
    end: NaiveDate,
    tz: Tz,
) -> ValidationReport {
    let canonical = canonicalize_cache_frame(records, tz);
    let total_rows = canonical.len();
    let valid_datetime_rows = canonical
        .iter()
        .filter(|row| !row.row.datetime_local.trim().is_empty())
        .count();
    let all_dates = canonical
        .iter()
        .filter_map(|row| parse_date(&row.row.date))
        .collect::<Vec<_>>();
    let min_date = all_dates
        .iter()
        .min()
        .map(|date| date.format("%Y-%m-%d").to_string());
    let max_date = all_dates
        .iter()
        .max()
        .map(|date| date.format("%Y-%m-%d").to_string());

    let in_range = canonical
        .iter()
        .filter(|row| {
            parse_date(&row.row.date)
                .map(|date| start <= date && date <= end)
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();
    let range_dates = in_range
        .iter()
        .filter_map(|row| parse_date(&row.row.date))
        .collect::<Vec<_>>();
    let range_min_date = range_dates
        .iter()
        .min()
        .map(|date| date.format("%Y-%m-%d").to_string());
    let range_max_date = range_dates
        .iter()
        .max()
        .map(|date| date.format("%Y-%m-%d").to_string());

    let key_rows = in_range
        .iter()
        .filter(|row| {
            !row.row.datetime_local.trim().is_empty()
                && !row.row.currency.trim().is_empty()
                && !row.row.event.trim().is_empty()
        })
        .collect::<Vec<_>>();
    let mut key_counts: BTreeMap<String, usize> = BTreeMap::new();
    for row in &key_rows {
        *key_counts.entry(key_of(&row.row)).or_default() += 1;
    }
    let range_duplicate_groups = key_counts.values().filter(|count| **count > 1).count();
    let range_duplicated_rows_including_first =
        key_counts.values().filter(|count| **count > 1).sum();
    let mut seen = std::collections::BTreeSet::new();
    let mut duplicate_samples = Vec::new();
    for row in &key_rows {
        if key_counts.get(&key_of(&row.row)).copied().unwrap_or(0) > 1 {
            let sample = DuplicateSample {
                datetime_local: row.row.datetime_local.clone(),
                currency: row.row.currency.clone(),
                event: row.row.event.clone(),
                source: row.row.source.clone(),
                schema_source: row.schema_source.clone(),
            };
            let marker = format!(
                "{}|{}|{}|{}|{}",
                sample.datetime_local,
                sample.currency,
                sample.event,
                sample.source,
                sample.schema_source
            );
            if seen.insert(marker) && duplicate_samples.len() < 10 {
                duplicate_samples.push(sample);
            }
        }
    }

    let source_counts = counts(in_range.iter().map(|row| row.row.source.clone()));
    let currency_counts = counts(in_range.iter().map(|row| row.row.currency.clone()));
    let impact_counts = counts(in_range.iter().map(|row| row.row.impact.clone()));
    let missing_source_rows = in_range
        .iter()
        .filter(|row| row.row.source.trim().is_empty())
        .count();
    let legacy_rows_in_range = in_range
        .iter()
        .filter(|row| row.schema_source == "legacy")
        .count();
    let missing_key_fields_rows = in_range
        .iter()
        .filter(|row| {
            row.row.datetime_local.trim().is_empty()
                || row.row.currency.trim().is_empty()
                || row.row.event.trim().is_empty()
        })
        .count();

    ValidationReport {
        total_rows,
        valid_datetime_rows,
        missing_datetime_rows: total_rows - valid_datetime_rows,
        min_date,
        max_date,
        range_rows: in_range.len(),
        range_min_date,
        range_max_date,
        range_duplicate_groups,
        range_duplicated_rows_including_first,
        source_counts,
        currency_counts,
        impact_counts,
        missing_source_rows,
        legacy_rows_in_range,
        missing_key_fields_rows,
        duplicate_samples,
    }
}

fn format_counts(title: &str, counts: &[(String, usize)], limit: usize, lines: &mut Vec<String>) {
    lines.push(format!("{title}:"));
    for (key, count) in counts.iter().take(limit) {
        lines.push(format!("  {key}: {count}"));
    }
}

/// Render the report in the legacy line-oriented format.
#[must_use]
pub fn format_validation_report(report: &ValidationReport) -> String {
    let none = "<none>";
    let mut lines = vec![
        format!("total rows: {}", report.total_rows),
        format!("valid datetime rows: {}", report.valid_datetime_rows),
        format!("missing datetime rows: {}", report.missing_datetime_rows),
        format!("min date: {}", report.min_date.as_deref().unwrap_or(none)),
        format!("max date: {}", report.max_date.as_deref().unwrap_or(none)),
        format!("range rows: {}", report.range_rows),
        format!(
            "range date min: {}",
            report.range_min_date.as_deref().unwrap_or(none)
        ),
        format!(
            "range date max: {}",
            report.range_max_date.as_deref().unwrap_or(none)
        ),
        format!("range duplicate groups: {}", report.range_duplicate_groups),
        format!(
            "range duplicated rows including first: {}",
            report.range_duplicated_rows_including_first
        ),
    ];
    format_counts(
        "source counts",
        &report.source_counts,
        usize::MAX,
        &mut lines,
    );
    format_counts("currency counts", &report.currency_counts, 20, &mut lines);
    format_counts(
        "impact counts",
        &report.impact_counts,
        usize::MAX,
        &mut lines,
    );
    lines.push(format!(
        "rows with missing source: {}",
        report.missing_source_rows
    ));
    lines.push(format!(
        "legacy rows inside requested range: {}",
        report.legacy_rows_in_range
    ));
    lines.push(format!(
        "rows with missing key fields: {}",
        report.missing_key_fields_rows
    ));
    if !report.duplicate_samples.is_empty() {
        lines.push("duplicate samples:".to_string());
        for sample in &report.duplicate_samples {
            lines.push(format!(
                "  {} {} {} {} {}",
                sample.datetime_local,
                sample.currency,
                sample.event,
                sample.source,
                sample.schema_source
            ));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
#[path = "cache_validation_tests.rs"]
mod tests;
