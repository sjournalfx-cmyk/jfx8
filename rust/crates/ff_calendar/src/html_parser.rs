//! ForexFactory calendar-table parser.
//!
//! Ports `parse_calendar_html`, `_parse_day_text` and `iter_weeks` from
//! `scripts/forexfactory/providers/forexfactory_html.py`, using the safe
//! tokenizer in [`crate::html_token`].

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use regex::Regex;

use crate::html_token::{tokenize, Tag, Token};
use crate::http::{join_url, unescape_html};
use crate::normalizer::{normalize_event, CalendarRow, RawEvent};
use crate::page_detection::normalize_text;

const CELLS: [&str; 8] = [
    "time", "currency", "impact", "event", "actual", "forecast", "previous", "date",
];

#[derive(Default)]
struct RowDraft {
    class_name: String,
    cells: BTreeMap<String, String>,
    detail_url: String,
    dateline: String,
}

fn cell_from_class(class_name: &str) -> Option<&'static str> {
    CELLS
        .into_iter()
        .find(|name| class_name.contains(&format!("calendar__{name}")))
}

fn apply_impact(row: &mut RowDraft, tag: &Tag) {
    if let Some(title) = tag.attr("title").filter(|value| !value.is_empty()) {
        row.cells.insert("impact".to_string(), title.to_string());
        return;
    }
    for (needle, value) in [
        ("icon--ff-impact-red", "High"),
        ("icon--ff-impact-ora", "Medium"),
        ("icon--ff-impact-yel", "Low"),
        ("icon--ff-impact-gra", "Non-Economic"),
    ] {
        if tag.has_class(needle) {
            row.cells.insert("impact".to_string(), value.to_string());
            return;
        }
    }
}

struct State {
    rows: Vec<RowDraft>,
    current: Option<RowDraft>,
    cell: Option<&'static str>,
}

fn handle_tag(state: &mut State, tag: &Tag) {
    if tag.name == "tr" {
        if tag.closing {
            if let Some(row) = state.current.take() {
                state.rows.push(row);
            }
            state.cell = None;
            return;
        }
        if tag.has_class("calendar__row") {
            state.cell = None;
            state.current = Some(RowDraft {
                class_name: tag.attr("class").unwrap_or("").to_string(),
                dateline: tag.attr("data-day-dateline").unwrap_or("").to_string(),
                ..RowDraft::default()
            });
        }
    }
    let Some(row) = state.current.as_mut() else {
        return;
    };
    match tag.name.as_str() {
        "td" => {
            state.cell = if tag.closing {
                None
            } else {
                cell_from_class(tag.attr("class").unwrap_or(""))
            };
        }
        "span" if !tag.closing && state.cell == Some("impact") => apply_impact(row, tag),
        "a" if !tag.closing => {
            if let Some(href) = tag.attr("href").filter(|value| !value.is_empty()) {
                if matches!(state.cell, Some("event" | "impact")) || href.contains("calendar/") {
                    row.detail_url = href.to_string();
                }
            }
        }
        _ => {}
    }
}

fn handle_text(state: &mut State, data: &str) {
    let Some(row) = state.current.as_mut() else {
        return;
    };
    let text = normalize_text(&unescape_html(data));
    if text.is_empty() {
        return;
    }
    if let Some(cell) = state.cell {
        let current = row.cells.get(cell).cloned().unwrap_or_default();
        row.cells.insert(
            cell.to_string(),
            normalize_text(&format!("{current} {text}")),
        );
    }
}

/// Parse a month/day cell such as `"Mon Dec 23"` using the fallback year.
#[must_use]
pub fn parse_day_text(text: &str, fallback: NaiveDate) -> Option<NaiveDate> {
    let pattern = Regex::new(r"\b([A-Za-z]{3})\s+(\d{1,2})\b").ok()?;
    let captures = pattern.captures(text)?;
    let month = month_number(&captures[1].to_lowercase())?;
    let day: u32 = captures[2].parse().ok()?;
    let mut year = fallback.year();
    if fallback.month() == 12 && month == 1 {
        year += 1;
    } else if fallback.month() == 1 && month == 12 {
        year -= 1;
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

fn month_number(name: &str) -> Option<u32> {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .map(|index| index as u32 + 1)
}

/// Iterate Monday-aligned weeks covering `start..=end`.
#[must_use]
pub fn iter_weeks(start: NaiveDate, end: NaiveDate) -> Vec<NaiveDate> {
    let mut current = start - Duration::days(i64::from(start.weekday().num_days_from_monday()));
    let mut weeks = Vec::new();
    while current <= end {
        weeks.push(current);
        current += Duration::days(7);
    }
    weeks
}

fn build_row(
    row: &RowDraft,
    current_day: NaiveDate,
    time_text: &str,
    base_url: &str,
    tz: Tz,
) -> CalendarRow {
    let cells = &row.cells;
    let mut raw = RawEvent::new();
    raw.insert("date".into(), current_day.format("%Y-%m-%d").to_string());
    raw.insert("time".into(), time_text.to_string());
    for key in [
        "currency", "impact", "event", "actual", "forecast", "previous",
    ] {
        raw.insert(key.to_string(), cells.get(key).cloned().unwrap_or_default());
    }
    raw.insert(
        "detail_url".into(),
        if row.detail_url.is_empty() {
            String::new()
        } else {
            join_url(base_url, &row.detail_url)
        },
    );
    raw.insert("source_url".into(), base_url.to_string());
    raw.insert("source".into(), "forexfactory-html".into());
    normalize_event(&raw, tz, "forexfactory-html")
}

/// Parse all calendar rows from an HTML page.
///
/// `fallback_date` supplies the year and the day for rows before the first
/// day-breaker. The returned rows are normalized but **not** date-filtered;
/// callers apply the requested range.
#[must_use]
pub fn parse_calendar_html(
    html: &str,
    base_url: &str,
    fallback_date: NaiveDate,
    tz: Tz,
) -> Vec<CalendarRow> {
    let mut state = State {
        rows: Vec::new(),
        current: None,
        cell: None,
    };
    for token in tokenize(html) {
        match token {
            Token::Tag(tag) => handle_tag(&mut state, &tag),
            Token::Text(text) => handle_text(&mut state, &text),
        }
    }
    if let Some(row) = state.current.take() {
        state.rows.push(row);
    }

    let mut current_day = fallback_date;
    let mut last_time = String::new();
    let mut events = Vec::new();
    for row in &state.rows {
        if !row.dateline.is_empty() {
            if let Ok(seconds) = row.dateline.parse::<i64>() {
                if let Some(dt) = DateTime::<Utc>::from_timestamp(seconds, 0) {
                    current_day = dt.with_timezone(&tz).date_naive();
                    last_time.clear();
                }
            }
        }
        if let Some(day_text) = row.cells.get("date").filter(|value| !value.is_empty()) {
            if let Some(parsed) = parse_day_text(day_text, current_day) {
                current_day = parsed;
                last_time.clear();
            }
        }
        if row.class_name.contains("day-breaker") || row.class_name.contains("no-event") {
            continue;
        }
        let currency = row.cells.get("currency").cloned().unwrap_or_default();
        let event = row.cells.get("event").cloned().unwrap_or_default();
        if currency.is_empty() || event.is_empty() {
            continue;
        }
        let time_text = match row.cells.get("time") {
            Some(value) if !value.is_empty() => {
                last_time.clone_from(value);
                value.clone()
            }
            _ => last_time.clone(),
        };
        events.push(build_row(row, current_day, &time_text, base_url, tz));
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture() -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ff_calendar_sample.html");
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn parses_sample_fixture() {
        let fallback = NaiveDate::from_ymd_opt(2024, 12, 23).unwrap();
        let rows = parse_calendar_html(
            &fixture(),
            "https://www.forexfactory.com/calendar",
            fallback,
            Tz::UTC,
        );
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].event, "Core Durable Goods Orders");
        assert_eq!(rows[0].impact, "High");
        assert_eq!(rows[0].time, "08:30:00");
        assert_eq!(rows[1].time, "08:30:00");
        assert_eq!(rows[1].currency, "EUR");
        assert_eq!(
            rows[1].detail_url,
            "https://www.forexfactory.com/calendar?day=dec23.2024#french"
        );
        assert_eq!(rows[3].date, "2024-12-24");
        assert_eq!(rows[3].impact, "Non-Economic");
        assert_eq!(rows[4].impact, "High Impact Expected");
        assert_eq!(rows[5].currency, "AUD");
    }

    #[test]
    fn parses_day_text_rollover() {
        let december = NaiveDate::from_ymd_opt(2024, 12, 31).unwrap();
        assert_eq!(
            parse_day_text("Jan 2", december),
            NaiveDate::from_ymd_opt(2025, 1, 2)
        );
        let january = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        assert_eq!(
            parse_day_text("Dec 31", january),
            NaiveDate::from_ymd_opt(2024, 12, 31)
        );
    }

    #[test]
    fn iterates_aligned_weeks() {
        let start = NaiveDate::from_ymd_opt(2024, 12, 26).unwrap();
        let end = NaiveDate::from_ymd_opt(2025, 1, 8).unwrap();
        let weeks = iter_weeks(start, end);
        assert_eq!(weeks.len(), 3);
        assert_eq!(weeks[0], NaiveDate::from_ymd_opt(2024, 12, 23).unwrap());
    }

    #[test]
    fn malformed_row_does_not_leak_cells() {
        let html = concat!(
            "<tr class=\"calendar__row\"><td class=\"calendar__cell calendar__currency\">USD",
            "<tr class=\"calendar__row\"><td class=\"calendar__cell calendar__event\">Second</tr>"
        );
        let rows = parse_calendar_html(
            html,
            "https://example.test/calendar",
            NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
            Tz::UTC,
        );
        assert!(rows
            .iter()
            .all(|row| row.event != "Second" || row.currency.is_empty()));
    }
}
