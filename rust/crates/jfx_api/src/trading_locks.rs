//! Server-side trading locks (`api/_lib/tradingLocks.ts`).
//!
//! Rules mirror the client discipline feature into the `portfolio_locks`
//! table so agent/API order paths cannot bypass them. Closes, SL/TP modifies
//! and cancels are NEVER gated — only new risk. Semantics are ported exactly,
//! including: a rule binds while enabled *including* during its 24h unlock
//! cooldown, pending loosenings apply only after their own 24h wait, and
//! future timestamps are ignored rather than clamped (clamping would shorten
//! the wait).

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 24h unlock cooldown (ms).
pub const LOCK_UNLOCK_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;
pub(crate) const FALLBACK_TZ: &str = "Africa/Johannesburg";

/// A pending rule change: new value + when it was requested (ISO-8601).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingChange<T> {
    /// Proposed new rule value.
    pub value: T,
    /// When the change was requested (`requestedAt`).
    #[serde(rename = "requestedAt")]
    pub requested_at: String,
}

/// Pair-whitelist rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PairWhitelistRule {
    /// Whether the rule is enabled.
    pub enabled: bool,
    /// Allowed broker symbol ids.
    #[serde(rename = "symbolIds", default)]
    pub symbol_ids: Vec<i64>,
    /// Optional id → name labels.
    #[serde(
        rename = "symbolNames",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub symbol_names: Option<BTreeMap<String, String>>,
    /// When unlock was requested (starts the 24h cooldown).
    #[serde(
        rename = "unlockRequestedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub unlock_requested_at: Option<String>,
    /// Pending change awaiting its 24h wait.
    #[serde(
        rename = "pendingChange",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub pending_change: Option<PendingChange<Value>>,
}

/// Max-trades-per-day rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MaxTradesRule {
    /// Whether the rule is enabled.
    pub enabled: bool,
    /// Max new positions per day (≥1 after normalization).
    #[serde(rename = "maxPerDay", default)]
    pub max_per_day: f64,
    /// When unlock was requested.
    #[serde(
        rename = "unlockRequestedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub unlock_requested_at: Option<String>,
    /// Pending change awaiting its 24h wait.
    #[serde(
        rename = "pendingChange",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub pending_change: Option<PendingChange<Value>>,
}

/// Lot-size guard rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LotGuardRule {
    /// Whether the rule is enabled.
    pub enabled: bool,
    /// Minimum lots (optional bound).
    #[serde(rename = "minLots", default, skip_serializing_if = "Option::is_none")]
    pub min_lots: Option<f64>,
    /// Maximum lots (optional bound).
    #[serde(rename = "maxLots", default, skip_serializing_if = "Option::is_none")]
    pub max_lots: Option<f64>,
    /// When unlock was requested.
    #[serde(
        rename = "unlockRequestedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub unlock_requested_at: Option<String>,
    /// Pending change awaiting its 24h wait.
    #[serde(
        rename = "pendingChange",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub pending_change: Option<PendingChange<Value>>,
}

/// All portfolio locks as stored in `portfolio_locks.locks` (JSONB).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PortfolioLocks {
    /// Pair whitelist rule.
    #[serde(
        rename = "pairWhitelist",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub pair_whitelist: Option<PairWhitelistRule>,
    /// Max-trades rule.
    #[serde(rename = "maxTrades", default, skip_serializing_if = "Option::is_none")]
    pub max_trades: Option<MaxTradesRule>,
    /// Lot guard rule.
    #[serde(rename = "lotGuard", default, skip_serializing_if = "Option::is_none")]
    pub lot_guard: Option<LotGuardRule>,
    /// Last update stamp (preserved, unread).
    #[serde(rename = "updatedAt", default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Parse an ISO-8601 timestamp to epoch ms (TS `Date.parse` subset).
///
/// Accepts RFC3339, `YYYY-MM-DDTHH:MM:SS[.fff]` (treated as UTC), and plain
/// dates `YYYY-MM-DD` (midnight UTC). Returns `None` when unparseable —
/// callers mirror TS treating that as "never elapsed".
#[must_use]
pub fn parse_ts_ms(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp_millis());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.fZ",
        "%Y-%m-%dT%H:%M:%SZ",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.fZ",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(naive.and_utc().timestamp_millis());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let midnight = date.and_hms_opt(0, 0, 0)?;
        return Some(midnight.and_utc().timestamp_millis());
    }
    None
}

/// Ms until an unlock request takes effect (≤0 when elapsed/absent/invalid).
#[must_use]
pub fn unlock_ms_remaining(unlock_requested_at: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = unlock_requested_at else {
        return 0;
    };
    match parse_ts_ms(text) {
        Some(t) => t + LOCK_UNLOCK_COOLDOWN_MS - now_ms,
        None => 0,
    }
}

/// A rule binds while enabled — including during its cooling countdown.
#[must_use]
pub fn is_rule_active(enabled: bool, unlock_requested_at: Option<&str>, now_ms: i64) -> bool {
    if !enabled {
        return false;
    }
    match unlock_requested_at {
        None => true,
        Some(req) => unlock_ms_remaining(Some(req), now_ms) > 0,
    }
}

/// `true` when a pending change has waited its full 24h. Future or malformed
/// timestamps never apply.
#[must_use]
pub fn pending_change_elapsed(requested_at: Option<&str>, now_ms: i64) -> bool {
    let Some(text) = requested_at else {
        return false;
    };
    let Some(t) = parse_ts_ms(text) else {
        return false;
    };
    if t > now_ms {
        return false;
    }
    t + LOCK_UNLOCK_COOLDOWN_MS <= now_ms
}

/// JS `Number(value)` for the JSON shapes locks are stored in.
fn js_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(*b as u8),
        _ => f64::NAN,
    }
}

fn finite_bound(value: &Value) -> Option<f64> {
    if value.is_null() || value.as_str() == Some("") {
        return None;
    }
    let n = js_number(value);
    if n.is_finite() {
        Some(n)
    } else {
        None
    }
}

fn unique_ids(values: &[Value]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for raw in values {
        let id = js_number(raw);
        if id.is_finite() {
            let as_i64 = id as i64;
            if !out.contains(&as_i64) {
                out.push(as_i64);
            }
        }
    }
    out
}

fn normalize_base(
    enabled: bool,
    unlock_requested_at: &Option<String>,
    has_pending: bool,
    pending_requested_at: Option<&str>,
    now_ms: i64,
) -> (bool, Option<String>, bool) {
    // Returns (enabled, unlock_requested_at, keep_pending).
    if !enabled {
        return (false, unlock_requested_at.clone(), false);
    }
    // TS: `if (unlockRequestedAt && remaining <= 0)` — note remaining is 0
    // for malformed timestamps too, which drops the rule. Mirror that.
    if let Some(req) = unlock_requested_at {
        if unlock_ms_remaining(Some(req), now_ms) <= 0 {
            return (false, None, false);
        }
    }
    if has_pending {
        let valid = pending_requested_at.is_some_and(|t| parse_ts_ms(t).is_some());
        if !valid {
            return (enabled, unlock_requested_at.clone(), false);
        }
    }
    (enabled, unlock_requested_at.clone(), has_pending)
}

/// Merge elapsed pending changes and drop expired cooling requests.
#[must_use]
pub fn normalize_locks(locks: &PortfolioLocks, now_ms: i64) -> PortfolioLocks {
    let mut out = locks.clone();
    if let Some(rule) = &mut out.pair_whitelist {
        let (enabled, unlock_req, keep_pending) = normalize_base(
            rule.enabled,
            &rule.unlock_requested_at,
            rule.pending_change.is_some(),
            rule.pending_change
                .as_ref()
                .map(|p| p.requested_at.as_str()),
            now_ms,
        );
        rule.enabled = enabled;
        rule.unlock_requested_at = unlock_req;
        if !keep_pending {
            rule.pending_change = None;
        } else if let Some(change) = &rule.pending_change {
            if pending_change_elapsed(Some(&change.requested_at), now_ms) {
                let value = &change.value;
                let next_ids = value
                    .get("symbolIds")
                    .and_then(Value::as_array)
                    .map(|a| unique_ids(a));
                let symbol_ids = match next_ids {
                    Some(ids) if !(ids.is_empty() && !rule.symbol_ids.is_empty()) => ids,
                    _ => rule.symbol_ids.clone(),
                };
                rule.symbol_ids = symbol_ids;
                if let Some(names) = value.get("symbolNames").and_then(Value::as_object) {
                    let mut merged = rule.symbol_names.clone().unwrap_or_default();
                    for (k, v) in names {
                        if let Some(s) = v.as_str() {
                            merged.insert(k.clone(), s.to_string());
                        }
                    }
                    rule.symbol_names = Some(merged);
                }
                rule.pending_change = None;
            }
        }
    }
    if let Some(rule) = &mut out.max_trades {
        let (enabled, unlock_req, keep_pending) = normalize_base(
            rule.enabled,
            &rule.unlock_requested_at,
            rule.pending_change.is_some(),
            rule.pending_change
                .as_ref()
                .map(|p| p.requested_at.as_str()),
            now_ms,
        );
        rule.enabled = enabled;
        rule.unlock_requested_at = unlock_req;
        if !keep_pending {
            rule.pending_change = None;
        } else if let Some(change) = &rule.pending_change {
            if pending_change_elapsed(Some(&change.requested_at), now_ms) {
                let pending_max = change.value.get("maxPerDay").map_or(f64::NAN, js_number);
                if pending_max.is_finite() {
                    rule.max_per_day = pending_max.floor().max(1.0);
                }
                rule.pending_change = None;
            }
        }
    }
    if let Some(rule) = &mut out.lot_guard {
        let (enabled, unlock_req, keep_pending) = normalize_base(
            rule.enabled,
            &rule.unlock_requested_at,
            rule.pending_change.is_some(),
            rule.pending_change
                .as_ref()
                .map(|p| p.requested_at.as_str()),
            now_ms,
        );
        rule.enabled = enabled;
        rule.unlock_requested_at = unlock_req;
        if !keep_pending {
            rule.pending_change = None;
        } else if let Some(change) = &rule.pending_change {
            if pending_change_elapsed(Some(&change.requested_at), now_ms) {
                if let Some(v) = change.value.get("minLots") {
                    rule.min_lots = finite_bound(v);
                }
                if let Some(v) = change.value.get("maxLots") {
                    rule.max_lots = finite_bound(v);
                }
                rule.pending_change = None;
            }
        }
    }
    out
}

pub use crate::trading_locks_eval::{
    cooldown_ms_remaining, day_key_in_tz, evaluate_locks, short_timezone_name, start_of_day_ms,
    LockInput, LockVerdict,
};
pub use crate::trading_locks_portfolio::{
    count_opens_today, deal_open_time, match_portfolios_for_account, to_lots, PortfolioBinding,
};

#[cfg(test)]
#[path = "trading_locks_tests.rs"]
mod tests;
