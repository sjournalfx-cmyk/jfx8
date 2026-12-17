//! IANA timezone resolution backed by `chrono-tz`.
//!
//! The legacy code used `dateutil.tz.gettz`, which silently returns `None` for
//! unknown names. The Rust port returns an explicit [`CalendarError`] so callers
//! fail fast with a usage error instead of stamping naive local times.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use crate::error::{CalendarError, Result};

/// Resolve a trimmed IANA timezone name such as `"UTC"` or `"Asia/Tehran"`.
///
/// # Errors
///
/// Returns [`CalendarError::InvalidTimezone`] when the name is not in the
/// `chrono-tz` database.
pub fn resolve(name: &str) -> Result<Tz> {
    name.trim()
        .parse::<Tz>()
        .map_err(|_| CalendarError::InvalidTimezone(name.to_string()))
}

/// Current wall-clock time in `tz`.
#[must_use]
pub fn now_in(tz: Tz) -> DateTime<Tz> {
    Utc::now().with_timezone(&tz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_zone() {
        assert_eq!(resolve("UTC").unwrap(), Tz::UTC);
        assert_eq!(resolve("Asia/Tehran").unwrap(), chrono_tz::Asia::Tehran);
    }

    #[test]
    fn rejects_unknown_zone() {
        let err = resolve("Mars/Olympus").unwrap_err();
        assert!(matches!(err, CalendarError::InvalidTimezone(_)));
    }

    #[test]
    fn trims_zone_name() {
        assert_eq!(resolve("  UTC  ").unwrap(), Tz::UTC);
    }
}
