//! Safe Rust port of JournalFX's ForexFactory economic-calendar scraper.
//!
//! The crate mirrors the legacy Python package `scripts/forexfactory/` plus the
//! `scripts/get_forexfactory_calendar.py` cache CLI:
//!
//! * [`normalizer`] turns provider text maps into the stable [`CalendarRow`]
//!   schema (legacy + canonical columns).
//! * [`providers`] contains saved-HTML, live-HTML, and export providers.
//! * [`csv_util`] / [`incremental`] own cache persistence and merging.
//! * [`cache_validation`] produces the operator validation report.
//! * [`cache_cli`] implements the JSON cache behaviour.
//!
//! The crate root forbids `unsafe` code. Network access is confined to
//! [`http::fetch_url`] and the live providers; all tests are offline.
//!
//! # Example
//!
//! ```
//! use ff_calendar::normalizer::{normalize_event, RawEvent};
//! use chrono_tz::Tz;
//!
//! let mut raw = RawEvent::new();
//! raw.insert("date".into(), "2024-12-23".into());
//! raw.insert("time".into(), "8:30am".into());
//! raw.insert("currency".into(), "usd".into());
//! raw.insert("event".into(), "CPI".into());
//! let row = normalize_event(&raw, Tz::UTC, "fixture");
//! assert_eq!(row.currency, "USD");
//! assert_eq!(row.time, "08:30:00");
//! ```

#![forbid(unsafe_code)]

pub mod cache_cli;
pub mod cache_validation;
pub mod cli_util;
pub mod csv_util;
pub mod date_logic;
pub mod datetime_parse;
pub mod error;
pub mod export_parse;
pub mod html_parser;
pub mod html_token;
pub mod http;
pub mod incremental;
pub mod normalizer;
pub mod page_detection;
pub mod providers;
pub mod timezone;

pub use datetime_parse::{parse_event_datetime, parse_ics_datetime};
pub use error::{CalendarError, ProviderError, Result};
pub use normalizer::{normalize_event, normalize_events, CalendarRow, RawEvent, CSV_COLUMNS};
pub use providers::{
    EconomicCalendarProvider, FetchOptions, ForexFactoryExportProvider, ForexFactoryHtmlProvider,
    SavedHtmlProvider,
};
