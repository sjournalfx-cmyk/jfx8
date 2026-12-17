//! Deterministic bar-replay engine.
//!
//! Ports `BarReplayEngine` from `bar_replay.py`: manual BUY/SELL entries at the
//! current close, standard 100,000-unit forex contract PnL, floating equity,
//! and a trade history. The pandas/MT5 coupling is removed, and the short-feed
//! and stale-equity bugs discovered in the audit are fixed.

use crate::bars::Bar;

/// Default number of bars visible before replay starts.
pub const DEFAULT_START_INDEX: usize = 20;

/// Forex standard contract size used by the legacy `calculate_pnl`.
pub const CONTRACT_SIZE: f64 = 100_000.0;

/// Trade side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Long position.
    Buy,
    /// Short position.
    Sell,
}

impl Side {
    /// Legacy string label (`"BUY"` / `"SELL"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Buy => "BUY",
            Self::Sell => "SELL",
        }
    }
}

/// An open position.
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    /// Side.
    pub side: Side,
    /// Entry price.
    pub entry_price: f64,
    /// Lots.
    pub lots: f64,
    /// Entry Unix seconds.
    pub entry_time: i64,
}

/// A closed trade.
#[derive(Clone, Debug, PartialEq)]
pub struct Trade {
    /// Side.
    pub side: Side,
    /// Entry price.
    pub entry_price: f64,
    /// Lots.
    pub lots: f64,
    /// Entry Unix seconds.
    pub entry_time: i64,
    /// Exit price.
    pub exit_price: f64,
    /// Exit Unix seconds.
    pub exit_time: i64,
    /// Realized PnL.
    pub pnl: f64,
}

/// Engine operation errors.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReplayError {
    /// A position is already open.
    #[error("you already have an open position; close it first")]
    PositionOpen,
    /// There is no position to close.
    #[error("no active trade to close")]
    NoPosition,
    /// The feed has no bars.
    #[error("no bars available")]
    NoData,
}

/// Cumulative performance statistics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// Starting balance.
    pub initial_balance: f64,
    /// Current realized balance.
    pub final_balance: f64,
    /// Realized PnL.
    pub total_pnl: f64,
    /// Number of closed trades.
    pub trades: usize,
    /// Winning trades (`pnl > 0`).
    pub wins: usize,
    /// Win rate percentage, `None` when no trades closed.
    pub win_rate: Option<f64>,
}

/// Stateful replay engine over a flat bar vector.
#[derive(Clone, Debug)]
pub struct ReplayEngine {
    /// Instrument label.
    pub symbol: String,
    /// Starting balance.
    pub initial_balance: f64,
    /// Realized balance.
    pub balance: f64,
    /// Balance plus floating PnL.
    pub equity: f64,
    /// Open position, if any.
    pub position: Option<Position>,
    /// Closed trades in order.
    pub history: Vec<Trade>,
    data: Vec<Bar>,
    current_idx: usize,
    max_idx: usize,
}

impl ReplayEngine {
    /// Create an engine over `data`.
    ///
    /// The start index is clamped to the last available bar, fixing the legacy
    /// short-feed `IndexError`.
    #[must_use]
    pub fn new(symbol: impl Into<String>, initial_balance: f64, data: Vec<Bar>) -> Self {
        let max_idx = data.len().saturating_sub(1);
        let current_idx = DEFAULT_START_INDEX.min(max_idx);
        Self {
            symbol: symbol.into(),
            initial_balance,
            balance: initial_balance,
            equity: initial_balance,
            position: None,
            history: Vec::new(),
            data,
            current_idx,
            max_idx,
        }
    }

    /// Number of bars loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when no bars are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Current cursor.
    #[must_use]
    pub fn current_index(&self) -> usize {
        self.current_idx
    }

    /// Bar at the cursor.
    #[must_use]
    pub fn current_bar(&self) -> Option<&Bar> {
        self.data.get(self.current_idx)
    }

    /// Calculate PnL for an open position at `current_price`.
    #[must_use]
    pub fn calculate_pnl(&self, current_price: f64) -> f64 {
        let Some(position) = &self.position else {
            return 0.0;
        };
        let difference = match position.side {
            Side::Buy => current_price - position.entry_price,
            Side::Sell => position.entry_price - current_price,
        };
        difference * CONTRACT_SIZE * position.lots
    }

    /// Advance one bar, updating floating equity.
    ///
    /// Returns `false` when the replay is already at the last bar.
    pub fn next_bar(&mut self) -> bool {
        if self.current_idx >= self.max_idx {
            return false;
        }
        self.current_idx += 1;
        let close = self.current_bar().map_or(0.0, |bar| bar.close);
        self.equity = if self.position.is_some() {
            self.balance + self.calculate_pnl(close)
        } else {
            self.balance
        };
        true
    }

    /// Open a position at the current close.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError::PositionOpen`] if a position exists, or
    /// [`ReplayError::NoData`] for an empty feed.
    pub fn open_trade(&mut self, side: Side, lots: f64) -> Result<(), ReplayError> {
        if self.position.is_some() {
            return Err(ReplayError::PositionOpen);
        }
        let Some(bar) = self.current_bar().copied() else {
            return Err(ReplayError::NoData);
        };
        self.position = Some(Position {
            side,
            entry_price: bar.close,
            lots,
            entry_time: bar.time,
        });
        self.equity = self.balance + self.calculate_pnl(bar.close);
        Ok(())
    }

    /// Close the open position at the current close.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError::NoPosition`] when flat.
    pub fn close_trade(&mut self) -> Result<(), ReplayError> {
        let Some(position) = self.position.clone() else {
            return Err(ReplayError::NoPosition);
        };
        let Some(bar) = self.current_bar().copied() else {
            return Err(ReplayError::NoData);
        };
        let difference = match position.side {
            Side::Buy => bar.close - position.entry_price,
            Side::Sell => position.entry_price - bar.close,
        };
        let pnl = difference * CONTRACT_SIZE * position.lots;
        self.balance += pnl;
        self.equity = self.balance;
        self.history.push(Trade {
            side: position.side,
            entry_price: position.entry_price,
            lots: position.lots,
            entry_time: position.entry_time,
            exit_price: bar.close,
            exit_time: bar.time,
            pnl,
        });
        self.position = None;
        Ok(())
    }

    /// Aggregate statistics.
    #[must_use]
    pub fn stats(&self) -> Stats {
        let wins = self.history.iter().filter(|trade| trade.pnl > 0.0).count();
        let win_rate = if self.history.is_empty() {
            None
        } else {
            Some((wins as f64 / self.history.len() as f64) * 100.0)
        };
        Stats {
            initial_balance: self.initial_balance,
            final_balance: self.balance,
            total_pnl: self.balance - self.initial_balance,
            trades: self.history.len(),
            wins,
            win_rate,
        }
    }

    /// Execute a comma-separated batch of legacy commands.
    ///
    /// Recognized commands: `n`/empty (next bar), `b`, `s`, `c`, `stats`, `q`.
    /// Returns human-readable warnings (for example, trying to open twice).
    pub fn execute_commands(&mut self, commands: &str) -> Vec<String> {
        self.execute_batch(commands, 0.1)
    }

    /// Execute a batch using an explicit lot size.
    ///
    /// The command grammar matches [`Self::execute_commands`].
    pub fn execute_batch(&mut self, commands: &str, lots: f64) -> Vec<String> {
        let mut warnings = Vec::new();
        for raw in commands.split(',') {
            match raw.trim().to_lowercase().as_str() {
                "" | "n" => {
                    if !self.next_bar() {
                        break;
                    }
                }
                "b" => {
                    if let Err(error) = self.open_trade(Side::Buy, lots) {
                        warnings.push(error.to_string());
                    }
                }
                "s" => {
                    if let Err(error) = self.open_trade(Side::Sell, lots) {
                        warnings.push(error.to_string());
                    }
                }
                "c" => {
                    if let Err(error) = self.close_trade() {
                        warnings.push(error.to_string());
                    }
                }
                "stats" => {}
                "q" => break,
                other => warnings.push(format!("unknown command: {other}")),
            }
        }
        warnings
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
