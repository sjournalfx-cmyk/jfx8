//! CSV persistence for the calendar cache.
//!
//! Ports `scripts/forexfactory/csv_util.py`. pandas is replaced by an explicit
//! `Vec<CalendarRow>` pipeline: synchronize legacy/canonical columns, stable
//! sort, keep-last deduplication, and an atomic temp-file rename.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::normalizer::{row_from_columns, CalendarRow, CSV_COLUMNS};

type RowKey = (String, String, String);

fn row_key(row: &CalendarRow) -> RowKey {
    (
        row.date_time.clone(),
        row.currency_legacy.clone(),
        row.event_legacy.clone(),
    )
}

fn sync_pair(new: &mut String, old: &mut String) {
    if new.trim().is_empty() {
        *new = old.clone();
    }
    if old.trim().is_empty() {
        *old = new.clone();
    }
}

fn trim_all(row: &mut CalendarRow) {
    for value in row.to_csv_fields_mut() {
        *value = value.trim().to_string();
    }
}

impl CalendarRow {
    fn to_csv_fields_mut(&mut self) -> [&mut String; 21] {
        [
            &mut self.date_time,
            &mut self.currency_legacy,
            &mut self.impact_legacy,
            &mut self.event_legacy,
            &mut self.actual_legacy,
            &mut self.forecast_legacy,
            &mut self.previous_legacy,
            &mut self.detail,
            &mut self.date,
            &mut self.time,
            &mut self.datetime_local,
            &mut self.datetime_utc,
            &mut self.currency,
            &mut self.impact,
            &mut self.event,
            &mut self.actual,
            &mut self.forecast,
            &mut self.previous,
            &mut self.source,
            &mut self.source_url,
            &mut self.detail_url,
        ]
    }
}

/// Ensure `path` exists with the canonical header, creating parents as needed.
pub fn ensure_csv_header(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut writer = writer(path)?;
    writer.write_record(CSV_COLUMNS)?;
    writer.flush()?;
    Ok(())
}

fn writer(path: &Path) -> Result<csv::Writer<fs::File>> {
    let file = fs::File::create(path)?;
    Ok(csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .quote_style(csv::QuoteStyle::Necessary)
        .from_writer(file))
}

/// Read arbitrary CSV records into named column maps.
///
/// Unlike the legacy code this returns parse errors instead of silently
/// replacing a corrupt cache with an empty table.
pub fn read_records(path: &Path) -> Result<Vec<BTreeMap<String, String>>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path)?;
    let headers = reader.headers()?.clone();
    let mut records = Vec::new();
    for record in reader.records() {
        let record = record?;
        let mut map = BTreeMap::new();
        for (index, header) in headers.iter().enumerate() {
            map.insert(
                header.to_string(),
                record.get(index).unwrap_or("").to_string(),
            );
        }
        records.push(map);
    }
    Ok(records)
}

/// Read the cache and normalize it. Missing files yield an empty table.
pub fn read_existing_data(path: &Path) -> Result<Vec<CalendarRow>> {
    let rows = read_records(path)?
        .iter()
        .map(row_from_columns)
        .collect::<Vec<_>>();
    Ok(normalize_calendar_frame(rows))
}

/// Synchronize columns, trim, sort, then drop duplicates keeping the last row.
#[must_use]
pub fn normalize_calendar_frame(mut rows: Vec<CalendarRow>) -> Vec<CalendarRow> {
    for row in &mut rows {
        sync_pair(&mut row.datetime_local, &mut row.date_time);
        sync_pair(&mut row.currency, &mut row.currency_legacy);
        sync_pair(&mut row.impact, &mut row.impact_legacy);
        sync_pair(&mut row.event, &mut row.event_legacy);
        sync_pair(&mut row.actual, &mut row.actual_legacy);
        sync_pair(&mut row.forecast, &mut row.forecast_legacy);
        sync_pair(&mut row.previous, &mut row.previous_legacy);
        trim_all(row);
    }
    if rows.is_empty() {
        return rows;
    }

    rows.sort_by(|a, b| {
        (
            a.datetime_local.as_str(),
            a.date_time.as_str(),
            a.currency.as_str(),
            a.currency_legacy.as_str(),
            a.event.as_str(),
            a.event_legacy.as_str(),
            u8::from(!a.detail.is_empty()),
        )
            .cmp(&(
                b.datetime_local.as_str(),
                b.date_time.as_str(),
                b.currency.as_str(),
                b.currency_legacy.as_str(),
                b.event.as_str(),
                b.event_legacy.as_str(),
                u8::from(!b.detail.is_empty()),
            ))
    });

    let mut last: HashMap<RowKey, usize> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        last.insert(row_key(row), index);
    }
    let deduped = rows
        .into_iter()
        .enumerate()
        .filter(|(index, row)| last.get(&row_key(row)) == Some(index))
        .map(|(_, row)| row)
        .collect::<Vec<_>>();

    let mut deduped = deduped;
    deduped.sort_by(|a, b| {
        (
            a.datetime_local.as_str(),
            a.date_time.as_str(),
            a.currency.as_str(),
            a.event.as_str(),
        )
            .cmp(&(
                b.datetime_local.as_str(),
                b.date_time.as_str(),
                b.currency.as_str(),
                b.event.as_str(),
            ))
    });
    deduped
}

/// Merge provider rows into the existing cache.
///
/// Existing rows keep their values; only an empty `Detail` is filled from the
/// incoming row. New keys are appended in input order.
#[must_use]
pub fn merge_new_data(existing: Vec<CalendarRow>, new_rows: Vec<CalendarRow>) -> Vec<CalendarRow> {
    let mut result = normalize_calendar_frame(existing);
    let new_rows = normalize_calendar_frame(new_rows);
    if result.is_empty() {
        return new_rows;
    }
    let mut index: HashMap<RowKey, usize> = result
        .iter()
        .enumerate()
        .map(|(position, row)| (row_key(row), position))
        .collect();
    for row in new_rows {
        let key = row_key(&row);
        if let Some(&position) = index.get(&key) {
            let target = &mut result[position];
            if target.detail.trim().is_empty() && !row.detail.trim().is_empty() {
                target.detail = row.detail;
            }
        } else {
            index.insert(key, result.len());
            result.push(row);
        }
    }
    result
}

fn temp_path(path: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let name = format!(".forexfactory-{}-{stamp}.csv", std::process::id());
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Normalize and atomically write the cache to `path`.
pub fn write_data_to_csv(rows: Vec<CalendarRow>, path: &Path) -> Result<()> {
    let rows = normalize_calendar_frame(rows);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let temporary = temp_path(path);
    let write = || -> Result<()> {
        let mut writer = writer(&temporary)?;
        writer.write_record(CSV_COLUMNS)?;
        for row in &rows {
            writer.write_record(row.to_csv_fields())?;
        }
        writer.flush()?;
        Ok(())
    };
    if let Err(error) = write() {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalizer::normalize_event;
    use crate::normalizer::RawEvent;

    fn row(date: &str, currency: &str, event: &str, detail: &str) -> CalendarRow {
        let mut raw = RawEvent::new();
        raw.insert("date".into(), date.into());
        raw.insert("currency".into(), currency.into());
        raw.insert("event".into(), event.into());
        raw.insert("detail".into(), detail.into());
        normalize_event(&raw, chrono_tz::Tz::UTC, "test")
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ff-calendar-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("cache.csv")
    }

    #[test]
    fn header_matches_schema() {
        let path = scratch("header");
        ensure_csv_header(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().next().unwrap(), CSV_COLUMNS.join(","));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn roundtrip_preserves_rows() {
        let path = scratch("roundtrip");
        let rows = vec![row("2024-12-23", "usd", "CPI", "")];
        write_data_to_csv(rows.clone(), &path).unwrap();
        let loaded = read_existing_data(&path).unwrap();
        assert_eq!(loaded, normalize_calendar_frame(rows));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn canonical_only_row_backfills_legacy_columns() {
        let path = scratch("canonical");
        let text = "datetime_local,currency,event\n2024-12-23T00:00:00+00:00,USD,CPI\n";
        fs::write(&path, text).unwrap();
        let loaded = read_existing_data(&path).unwrap();
        assert_eq!(loaded[0].date_time, "2024-12-23T00:00:00+00:00");
        assert_eq!(loaded[0].currency_legacy, "USD");
        assert_eq!(loaded[0].event_legacy, "CPI");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn merge_fills_missing_detail() {
        let existing = vec![row("2024-12-23", "USD", "CPI", "")];
        let incoming = vec![row("2024-12-23", "USD", "CPI", "new detail")];
        let merged = merge_new_data(existing, incoming);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].detail, "new detail");
    }

    #[test]
    fn merge_keeps_existing_detail() {
        let existing = vec![row("2024-12-23", "USD", "CPI", "keep")];
        let incoming = vec![row("2024-12-23", "USD", "CPI", "ignore")];
        let merged = merge_new_data(existing, incoming);
        assert_eq!(merged[0].detail, "keep");
    }

    #[test]
    fn dedupe_keeps_last_detail() {
        let rows = vec![
            row("2024-12-23", "USD", "CPI", ""),
            row("2024-12-23", "USD", "CPI", "filled"),
        ];
        let normalized = normalize_calendar_frame(rows);
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].detail, "filled");
    }

    #[test]
    fn normalize_is_idempotent() {
        let once = normalize_calendar_frame(vec![row("2024-12-23", "usd", "CPI", "")]);
        let twice = normalize_calendar_frame(once.clone());
        assert_eq!(once, twice);
    }
}
