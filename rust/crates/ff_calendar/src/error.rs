//! Error types shared by the ForexFactory calendar port.
//!
//! The legacy package used a small `ProviderError(RuntimeError)` plus bare
//! `except` blocks. The Rust port models every recoverable failure as a typed
//! [`CalendarError`] so callers can decide whether to fall back to a cache,
//! print a usage error, or abort.

use std::fmt;

/// A provider-level failure, mirroring the legacy `ProviderError`.
///
/// `reason` is a stable machine token (`security_verification`,
/// `calendar_selector_missing`, ...) and `message` is human readable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderError {
    /// Stable machine-readable reason token.
    pub reason: String,
    /// Human-readable explanation.
    pub message: String,
}

impl ProviderError {
    /// Create a provider error from a stable reason token and a message.
    #[must_use]
    pub fn new(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ProviderError {}

/// Errors produced by the calendar library and CLI.
#[derive(Debug, thiserror::Error)]
pub enum CalendarError {
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// CSV parse or write failure.
    #[error("CSV error: {0}")]
    Csv(#[from] csv::Error),
    /// JSON parse or write failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// A provider could not fetch or validate data.
    #[error("{0}")]
    Provider(#[from] ProviderError),
    /// The requested IANA timezone is unknown.
    #[error("unknown timezone: {0}")]
    InvalidTimezone(String),
    /// A date or datetime string could not be parsed.
    #[error("invalid date/time: {0}")]
    InvalidDateTime(String),
    /// HTTP transport failure.
    #[error("could not fetch {url}: {message}")]
    Http {
        /// URL that was requested.
        url: String,
        /// Transport-level explanation.
        message: String,
    },
    /// Any other actionable error.
    #[error("{0}")]
    Message(String),
}

impl CalendarError {
    /// Convenience constructor for a generic message error.
    #[must_use]
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    /// Return the provider reason token when this is a provider error.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Provider(inner) => Some(&inner.reason),
            _ => None,
        }
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, CalendarError>;
