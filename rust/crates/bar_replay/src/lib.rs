//! Safe Rust port of JournalFX's deterministic bar-replay engine.
//!
//! The legacy `bar_replay.py` imported `MetaTrader5` at module load and read
//! bars from the broker terminal. Phase 1 deliberately keeps MT5 out of scope,
//! so this crate consumes a CSV [`Bar`] feed and exposes:
//!
//! * [`ReplayEngine`] — replay cursor, manual trades, PnL, equity, statistics.
//! * [`bars`] — CSV loader.
//! * [`summary`] — human-readable and JSON summaries (parity-tested).
//!
//! # Example
//!
//! ```
//! use bar_replay::{Bar, ReplayEngine, Side};
//!
//! let bars = vec![
//!     Bar { time: 0, open: 1.0, high: 1.0, low: 1.0, close: 1.0 },
//! ];
//! let mut engine = ReplayEngine::new("EURUSD", 10_000.0, bars);
//! engine.open_trade(Side::Buy, 0.1).unwrap();
//! assert!((engine.calculate_pnl(1.1) - 1_000.0).abs() < 1e-9);
//! ```

#![forbid(unsafe_code)]

pub mod bars;
pub mod engine;
pub mod summary;

pub use bars::{load_bars_csv, load_bars_str, Bar, BarError};
pub use engine::{
    ReplayEngine, ReplayError, Side, Stats, Trade, CONTRACT_SIZE, DEFAULT_START_INDEX,
};
pub use summary::{format_time, render_json, render_text};
