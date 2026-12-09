//! Property-based checks for normalization and date-parameter builders.

use chrono::NaiveDate;
use ff_calendar::date_logic::build_url_for_partial_range;
use ff_calendar::normalizer::{normalize_event, normalize_events, RawEvent};
use proptest::prelude::*;

fn raw(pairs: &[(&str, &str)]) -> RawEvent {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

proptest! {
    #[test]
    fn currency_is_always_uppercased(code in "[a-zA-Z]{3}") {
        let row = normalize_event(
            &raw(&[("date", "2024-12-23"), ("currency", &code)]),
            chrono_tz::Tz::UTC,
            "",
        );
        prop_assert_eq!(row.currency, code.to_uppercase());
    }

    #[test]
    fn date_parameters_contain_both_year_tokens(
        y1 in 2000i32..2100,
        m1 in 1u32..13,
        d1 in 1u32..29,
        y2 in 2000i32..2100,
        m2 in 1u32..13,
        d2 in 1u32..29,
    ) {
        let start = NaiveDate::from_ymd_opt(y1, m1, d1).unwrap();
        let end = NaiveDate::from_ymd_opt(y2, m2, d2).unwrap();
        let parameter = build_url_for_partial_range(start, end);
        let start_token = format!("{:04}", y1);
        let end_token = format!("{:04}", y2);
        prop_assert!(parameter.contains(&start_token));
        prop_assert!(parameter.contains(&end_token));
        prop_assert!(parameter.starts_with("range="));
    }

    #[test]
    fn normalize_event_is_deterministic(
        event in "[A-Za-z ]{1,20}",
        currency in "[a-z]{3}",
    ) {
        let raw_row = raw(&[("date", "2024-12-23"), ("currency", &currency), ("event", &event)]);
        let once = normalize_events(std::slice::from_ref(&raw_row), chrono_tz::Tz::UTC, "prop");
        let twice = normalize_events(std::slice::from_ref(&raw_row), chrono_tz::Tz::UTC, "prop");
        prop_assert_eq!(once, twice);
    }
}
