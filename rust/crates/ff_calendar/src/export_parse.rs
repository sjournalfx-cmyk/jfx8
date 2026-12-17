//! Parsers for ForexFactory export payloads (JSON, CSV, XML, ICS).
//!
//! Ports the pure `_parse_*` methods of
//! `scripts/forexfactory/providers/forexfactory_export.py` into free functions
//! that are easy to test without network access.

use chrono_tz::Tz;
use regex::Regex;
use serde_json::Value;

use crate::datetime_parse::{isoformat, parse_ics_datetime};
use crate::error::{CalendarError, ProviderError, Result};
use crate::http::unescape_html;
use crate::normalizer::RawEvent;

/// Supported export formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// JSON array export.
    Json,
    /// CSV export.
    Csv,
    /// XML export.
    Xml,
    /// iCalendar export.
    Ics,
}

impl ExportFormat {
    /// Parse a CLI `--export-format` value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "csv" => Some(Self::Csv),
            "xml" => Some(Self::Xml),
            "ics" => Some(Self::Ics),
            _ => None,
        }
    }

    /// Canonical lowercase name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Xml => "xml",
            Self::Ics => "ics",
        }
    }

    /// Link suffix used to select an export URL.
    #[must_use]
    pub fn suffix(self) -> String {
        format!(".{}", self.as_str())
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn json_field(object: &serde_json::Map<String, Value>, key: &str) -> String {
    object.get(key).map(value_to_string).unwrap_or_default()
}

fn parse_json(text: &str) -> Result<Vec<RawEvent>> {
    let value: Value = serde_json::from_str(text)?;
    let array = value.as_array().ok_or_else(|| {
        ProviderError::new(
            "invalid_export_payload",
            "JSON export did not contain a list of events.",
        )
    })?;
    let mut events = Vec::new();
    for item in array {
        let Some(object) = item.as_object() else {
            continue;
        };
        let mut raw = RawEvent::new();
        for (key, value) in [
            ("title", json_field(object, "title")),
            ("country", json_field(object, "country")),
            ("datetime", json_field(object, "date")),
            ("impact", json_field(object, "impact")),
            ("actual", json_field(object, "actual")),
            ("forecast", json_field(object, "forecast")),
            ("previous", json_field(object, "previous")),
            ("url", json_field(object, "url")),
        ] {
            raw.insert(key.to_string(), value);
        }
        raw.insert("source".into(), "forexfactory-export".into());
        events.push(raw);
    }
    Ok(events)
}

fn parse_csv(text: &str) -> Result<Vec<RawEvent>> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let mut events = Vec::new();
    for record in reader.records() {
        let record = record?;
        let mut columns = std::collections::BTreeMap::new();
        for (index, header) in headers.iter().enumerate() {
            columns.insert(
                header.to_string(),
                record.get(index).unwrap_or("").to_string(),
            );
        }
        let mut raw = RawEvent::new();
        for (target, source) in [
            ("title", "Title"),
            ("country", "Country"),
            ("date", "Date"),
            ("time", "Time"),
            ("impact", "Impact"),
            ("actual", "Actual"),
            ("forecast", "Forecast"),
            ("previous", "Previous"),
            ("url", "URL"),
        ] {
            raw.insert(
                target.to_string(),
                columns.get(source).cloned().unwrap_or_default(),
            );
        }
        raw.insert("source".into(), "forexfactory-export".into());
        events.push(raw);
    }
    Ok(events)
}

fn parse_children(block: &str) -> Vec<(String, String)> {
    let mut children = Vec::new();
    let mut rest = block;
    while let Some(open) = rest.find('<') {
        let after_open = &rest[open + 1..];
        if after_open.starts_with('/') || after_open.starts_with('!') || after_open.starts_with('?')
        {
            break;
        }
        let name_end = after_open
            .find(|ch: char| ch.is_whitespace() || ch == '>' || ch == '/')
            .unwrap_or(after_open.len());
        let name = &after_open[..name_end];
        if name.is_empty() {
            rest = &after_open[name_end..];
            continue;
        }
        let Some(close_bracket) = after_open.find('>') else {
            break;
        };
        if after_open[..close_bracket].trim_end().ends_with('/') {
            rest = &after_open[close_bracket + 1..];
            continue;
        }
        let content = &after_open[close_bracket + 1..];
        let closing = format!("</{name}");
        let Some(close_index) = content.to_lowercase().find(&closing.to_lowercase()) else {
            break;
        };
        children.push((
            name.to_lowercase(),
            unescape_html(&content[..close_index]).trim().to_string(),
        ));
        rest = &content[close_index + closing.len()..];
        if let Some(after) = rest.strip_prefix('>') {
            rest = after;
        }
    }
    children
}

fn parse_xml(text: &str) -> Result<Vec<RawEvent>> {
    let event_re = Regex::new(r"(?is)<event\b[^>]*>(.*?)</event>")
        .map_err(|error| CalendarError::msg(error.to_string()))?;
    let mut events = Vec::new();
    for event in event_re.captures_iter(text) {
        let mut raw = RawEvent::new();
        for (name, value) in parse_children(&event[1]) {
            raw.insert(name, value);
        }
        raw.insert("source".into(), "forexfactory-export".into());
        events.push(raw);
    }
    Ok(events)
}

fn unfold_ics(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(&raw[1..]);
            }
        } else {
            lines.push(raw.trim().to_string());
        }
    }
    lines
}

fn desc_value(description: &str, key: &str) -> String {
    let pattern = format!(r"{key}:\s*([^\n]+)");
    Regex::new(&pattern)
        .ok()
        .and_then(|re| re.captures(description))
        .map(|caps| caps[1].trim().to_string())
        .unwrap_or_default()
}

fn desc_url(description: &str) -> String {
    Regex::new(r"https?://\S+")
        .ok()
        .and_then(|re| re.find(description))
        .map(|found| found.as_str().trim().to_string())
        .unwrap_or_default()
}

fn parse_ics(text: &str, tz: Tz) -> Result<Vec<RawEvent>> {
    let mut blocks: Vec<std::collections::BTreeMap<String, String>> = Vec::new();
    let mut current: Option<std::collections::BTreeMap<String, String>> = None;
    for line in unfold_ics(text) {
        if line == "BEGIN:VEVENT" {
            current = Some(std::collections::BTreeMap::new());
        } else if line == "END:VEVENT" {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
        } else if let Some(block) = current.as_mut() {
            if let Some((key, value)) = line.split_once(':') {
                let key = key.split(';').next().unwrap_or(key).to_uppercase();
                block.insert(key, value.replace("\\n", "\n"));
            }
        }
    }
    let strip_prefix =
        Regex::new(r"^[^\w]+").map_err(|error| CalendarError::msg(error.to_string()))?;
    let mut events = Vec::new();
    for block in blocks {
        let description = block.get("DESCRIPTION").cloned().unwrap_or_default();
        let summary = block.get("SUMMARY").cloned().unwrap_or_default();
        let title = strip_prefix.replace(&summary, "").trim().to_string();
        let datetime = parse_ics_datetime(block.get("DTSTART").map_or("", String::as_str), tz)
            .map(|value| isoformat(&value))
            .unwrap_or_default();
        let mut raw = RawEvent::new();
        raw.insert("title".into(), title);
        raw.insert("datetime".into(), datetime);
        raw.insert("impact".into(), desc_value(&description, "Impact"));
        raw.insert("forecast".into(), desc_value(&description, "Forecast"));
        raw.insert("previous".into(), desc_value(&description, "Previous"));
        raw.insert("url".into(), desc_url(&description));
        raw.insert("source".into(), "forexfactory-export".into());
        events.push(raw);
    }
    Ok(events)
}

/// Parse an export payload into raw provider events.
///
/// # Errors
///
/// Returns a provider error when a JSON payload is not an array, or a CSV/JSON
/// syntax error when the payload cannot be decoded.
pub fn parse_export(format: ExportFormat, text: &str, tz: Tz) -> Result<Vec<RawEvent>> {
    match format {
        ExportFormat::Json => parse_json(text),
        ExportFormat::Csv => parse_csv(text),
        ExportFormat::Xml => parse_xml(text),
        ExportFormat::Ics => parse_ics(text, tz),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_export() {
        let text = r#"[{"title":"CPI","country":"USD","date":"2024-12-23T08:30:00Z","impact":"High","actual":"0.4%","url":"https://x"}]"#;
        let events = parse_export(ExportFormat::Json, text, Tz::UTC).unwrap();
        assert_eq!(events[0].get("title").unwrap(), "CPI");
        assert_eq!(events[0].get("datetime").unwrap(), "2024-12-23T08:30:00Z");
        assert_eq!(events[0].get("source").unwrap(), "forexfactory-export");
    }

    #[test]
    fn rejects_non_array_json() {
        let error = parse_export(ExportFormat::Json, "{}", Tz::UTC).unwrap_err();
        assert_eq!(error.reason(), Some("invalid_export_payload"));
    }

    #[test]
    fn parses_csv_export() {
        let text = "Title,Country,Date,Time,Impact,Actual,Forecast,Previous,URL\nCPI,USD,2024-12-23,8:30am,High,0.4%,0.2%,0.1%,https://x\n";
        let events = parse_export(ExportFormat::Csv, text, Tz::UTC).unwrap();
        assert_eq!(events[0].get("date").unwrap(), "2024-12-23");
        assert_eq!(events[0].get("time").unwrap(), "8:30am");
    }

    #[test]
    fn parses_xml_export() {
        let text = "<root><event><title>CPI</title><country>USD</country><date>2024-12-23</date></event></root>";
        let events = parse_export(ExportFormat::Xml, text, Tz::UTC).unwrap();
        assert_eq!(events[0].get("title").unwrap(), "CPI");
        assert_eq!(events[0].get("date").unwrap(), "2024-12-23");
    }

    #[test]
    fn parses_ics_export() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:USD CPI\nDTSTART:20241223T083000Z\nDESCRIPTION:Impact: High\\nForecast: 0.2%\\nhttps://x\nEND:VEVENT\nEND:VCALENDAR\n";
        let events = parse_export(ExportFormat::Ics, text, Tz::UTC).unwrap();
        assert_eq!(events[0].get("title").unwrap(), "USD CPI");
        assert_eq!(events[0].get("impact").unwrap(), "High");
        assert_eq!(events[0].get("forecast").unwrap(), "0.2%");
        assert_eq!(events[0].get("url").unwrap(), "https://x");
    }
}
