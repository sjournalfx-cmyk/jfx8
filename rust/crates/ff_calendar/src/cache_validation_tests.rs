//! Unit tests kept beside the implementation; loaded via `#[path]`.

use super::*;

fn record(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

#[test]
fn distinguishes_legacy_and_canonical() {
    let records = vec![
        record(&[
            ("DateTime", "2024-12-23T08:30:00+00:00"),
            ("Currency", "USD"),
            ("Event", "CPI"),
        ]),
        record(&[
            ("datetime_local", "2024-12-23T09:30:00+00:00"),
            ("currency", "EUR"),
            ("event", "PMI"),
            ("source", "x"),
        ]),
    ];
    let rows = canonicalize_cache_frame(&records, Tz::UTC);
    assert_eq!(rows[0].schema_source, "legacy");
    assert_eq!(rows[1].schema_source, "canonical");
    assert!(rows[1].has_source);
}

#[test]
fn counts_duplicates_and_legacy_rows() {
    let records = vec![
        record(&[
            ("DateTime", "2024-12-23T08:30:00+00:00"),
            ("Currency", "USD"),
            ("Event", "CPI"),
        ]),
        record(&[
            ("DateTime", "2024-12-23T08:30:00+00:00"),
            ("Currency", "USD"),
            ("Event", "CPI"),
        ]),
    ];
    let report = validate_cache_frame(
        &records,
        NaiveDate::from_ymd_opt(2024, 12, 23).unwrap(),
        NaiveDate::from_ymd_opt(2024, 12, 24).unwrap(),
        Tz::UTC,
    );
    assert_eq!(report.total_rows, 2);
    assert_eq!(report.valid_datetime_rows, 2);
    assert_eq!(report.range_duplicate_groups, 1);
    assert_eq!(report.range_duplicated_rows_including_first, 2);
    assert_eq!(report.legacy_rows_in_range, 2);
    assert_eq!(report.missing_source_rows, 2);
}

#[test]
fn formats_expected_lines() {
    let records = vec![record(&[
        ("DateTime", "2024-12-23T08:30:00+00:00"),
        ("Currency", "USD"),
        ("Event", "CPI"),
        ("Impact", "High"),
    ])];
    let report = validate_cache_frame(
        &records,
        NaiveDate::from_ymd_opt(2024, 12, 23).unwrap(),
        NaiveDate::from_ymd_opt(2024, 12, 23).unwrap(),
        Tz::UTC,
    );
    let text = format_validation_report(&report);
    assert!(text.contains("total rows: 1"));
    assert!(text.contains("legacy rows inside requested range: 1"));
    assert!(text.contains("  High: 1"));
}
