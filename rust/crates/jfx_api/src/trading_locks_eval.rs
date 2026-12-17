//! Lock evaluation + timezone/day helpers (split from `trading_locks`).

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

use crate::trading_locks::{
    is_rule_active, normalize_locks, unlock_ms_remaining, PortfolioLocks, FALLBACK_TZ,
};

/// Short timezone label (`SAST`, `EST`, …) with IANA id as fallback.
#[must_use]
pub fn short_timezone_name(tz: Option<&str>, now_ms: i64) -> String {
    let zone = tz.filter(|t| !t.is_empty()).unwrap_or(FALLBACK_TZ);
    if let Ok(parsed) = zone.parse::<Tz>() {
        if let Some(dt) = Utc
            .timestamp_millis_opt(now_ms)
            .single()
            .map(|u| u.with_timezone(&parsed))
        {
            let label = dt.format("%Z").to_string();
            let upper = label.to_ascii_uppercase();
            if !label.is_empty()
                && !upper.starts_with("GMT")
                && !upper.starts_with("UTC")
                && !label.starts_with('+')
                && !label.starts_with('-')
            {
                return label;
            }
        }
    }
    zone.to_string()
}

/// `YYYY-MM-DD` day key for a timestamp in `tz` (UTC fallback on bad tz —
/// TS falls back to the server-local zone; documented deviation).
#[must_use]
pub fn day_key_in_tz(timestamp_ms: i64, tz: Option<&str>) -> String {
    let zone = tz.filter(|t| !t.is_empty()).unwrap_or(FALLBACK_TZ);
    let dt = Utc
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).unwrap_or_default());
    if let Ok(parsed) = zone.parse::<Tz>() {
        dt.with_timezone(&parsed).format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

/// UTC ms of local-midnight starting `day_key` in `tz` (invalid → `now_ms`,
/// mirroring TS `Date.now()`).
#[must_use]
pub fn start_of_day_ms(day_key: &str, tz: &str, now_ms: i64) -> i64 {
    let (Ok(date), Ok(parsed)) = (
        NaiveDate::parse_from_str(day_key, "%Y-%m-%d"),
        tz.parse::<Tz>(),
    ) else {
        return now_ms;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return now_ms;
    };
    parsed
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(now_ms, |dt| dt.timestamp_millis())
}

/// Outcome of [`evaluate_locks`].
#[derive(Debug, Clone, PartialEq)]
pub enum LockVerdict {
    /// Order may proceed.
    Allowed,
    /// Order blocked by a rule.
    Blocked {
        /// Rule name (`pairWhitelist` | `maxTrades` | `lotGuard`).
        rule: &'static str,
        /// Human-readable message (exact TS strings).
        message: String,
        /// `count_unavailable` for the max-trades blind spot.
        reason: Option<&'static str>,
    },
}

/// Inputs to [`evaluate_locks`].
#[derive(Debug, Clone, Copy)]
pub struct LockInput<'a> {
    /// Broker symbol id (`NaN` when unknown — fails the whitelist).
    pub symbol_id: f64,
    /// Order volume in lots.
    pub volume_lots: f64,
    /// Fills opened today, `None` = could not confirm (blocks maxTrades).
    pub fills_today: Option<i64>,
    /// User timezone for the reset message.
    pub timezone: Option<&'a str>,
}

/// Evaluate all locks for a proposed new-risk order (exact TS semantics).
#[must_use]
pub fn evaluate_locks(
    locks: Option<&PortfolioLocks>,
    input: &LockInput<'_>,
    now_ms: i64,
) -> LockVerdict {
    let Some(locks) = locks else {
        return LockVerdict::Allowed;
    };
    let effective = normalize_locks(locks, now_ms);

    if let Some(rule) = &effective.pair_whitelist {
        if is_rule_active(rule.enabled, rule.unlock_requested_at.as_deref(), now_ms) {
            let allowed: Vec<i64> = rule.symbol_ids.clone();
            if !input.symbol_id.is_finite()
                || !allowed.contains(&(input.symbol_id as i64))
                || input.symbol_id.fract() != 0.0
            {
                return LockVerdict::Blocked {
                    rule: "pairWhitelist",
                    message: "This pair isn't on the portfolio's allowed-pairs list.".to_string(),
                    reason: None,
                };
            }
        }
    }

    if let Some(rule) = &effective.max_trades {
        if is_rule_active(rule.enabled, rule.unlock_requested_at.as_deref(), now_ms) {
            let max = (if rule.max_per_day.is_finite() && rule.max_per_day > 0.0 {
                rule.max_per_day
            } else {
                1.0
            })
            .floor()
            .max(1.0) as i64;
            let Some(fills) = input.fills_today else {
                return LockVerdict::Blocked {
                    rule: "maxTrades",
                    message: "Couldn't confirm today's trade count. Try again in a moment."
                        .to_string(),
                    reason: Some("count_unavailable"),
                };
            };
            if fills >= max {
                return LockVerdict::Blocked {
                    rule: "maxTrades",
                    message: format!(
                        "Daily limit reached ({fills}/{max}) — resets 00:00 {}.",
                        short_timezone_name(input.timezone, now_ms)
                    ),
                    reason: None,
                };
            }
        }
    }

    if let Some(rule) = &effective.lot_guard {
        if is_rule_active(rule.enabled, rule.unlock_requested_at.as_deref(), now_ms) {
            let (min, max) = (rule.min_lots, rule.max_lots);
            if let (Some(min_v), Some(max_v)) = (min, max) {
                if min_v > max_v {
                    return LockVerdict::Blocked {
                        rule: "lotGuard",
                        message:
                            "Lot limits are invalid (min above max). Fix them in Trading Locks."
                                .to_string(),
                        reason: None,
                    };
                }
            }
            let vol = input.volume_lots;
            if min.is_some_and(|m| vol < m) || max.is_some_and(|m| vol > m) {
                let shown = if vol.is_finite() {
                    trim_number(vol)
                } else {
                    "?".to_string()
                };
                return LockVerdict::Blocked {
                    rule: "lotGuard",
                    message: format!("Lot size {shown} is outside the allowed range."),
                    reason: None,
                };
            }
        }
    }

    LockVerdict::Allowed
}

pub(crate) fn trim_number(value: f64) -> String {
    // JS template interpolation of a number.
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

/// Whether the rule's unlock cooldown is still running (for summaries).
#[must_use]
pub fn cooldown_ms_remaining(unlock_requested_at: Option<&str>, now_ms: i64) -> i64 {
    unlock_ms_remaining(unlock_requested_at, now_ms).max(0)
}
