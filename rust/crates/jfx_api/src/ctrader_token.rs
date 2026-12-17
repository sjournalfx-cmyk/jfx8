//! Per-user cTrader access-token resolution (`api/_lib/ctraderSession.ts`
//! `loadUserCtraderAccessToken`, unified with the `trade.ts` copy which adds
//! `forceMint`).
//!
//! Invariants (AGENTS.md §3a): serve the cached access token while valid
//! (refresh tokens are single-use — never mint eagerly); every mint takes
//! the 30s DB lease first and releases it in `finally`; the rotated pair is
//! always persisted, and persist failures propagate (never swallowed).

use serde_json::{json, Value};

use crate::ctrader::parse_is_demo;
use crate::ctrader_broker::CtraderBroker;
use crate::trading_locks::{
    cooldown_ms_remaining, is_rule_active, normalize_locks, parse_ts_ms, PortfolioBinding,
    PortfolioLocks,
};
use crate::upstream::{PersistTokenArgs, Upstream};

/// A resolved user access token + stored defaults.
#[derive(Debug, Clone)]
pub struct ConnectedAccess {
    /// Access token to present to the broker.
    pub access_token: String,
    /// Stored default account id, if any.
    pub default_account_id: Option<i64>,
    /// Stored default demo/live flag (demo unless stored otherwise).
    pub default_is_demo: bool,
}

fn row_defaults(row: Option<&Value>) -> (Option<i64>, bool) {
    let Some(row) = row else { return (None, true) };
    let default_account_id = row
        .get("default_account_id")
        .filter(|v| !v.is_null())
        .map(|v| crate::ctrader::js_number(Some(v)))
        .filter(|n| n.is_finite() && *n != 0.0)
        .map(|n| n as i64);
    let is_demo = match row.get("is_demo") {
        Some(v) => parse_is_demo(Some(v), true),
        None => true,
    };
    (default_account_id, is_demo)
}

fn cache_is_valid(row: Option<&Value>, now_ms: i64) -> bool {
    let Some(row) = row else { return false };
    let token_ok = row
        .get("access_token")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.is_empty());
    let expires_at = row
        .get("access_token_expires_at")
        .and_then(Value::as_str)
        .and_then(parse_ts_ms);
    token_ok && expires_at.is_some_and(|t| t > now_ms + 60_000)
}

fn cached_access(row: Option<&Value>) -> String {
    row.and_then(|r| r.get("access_token"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Resolve a user's access token: cached value while valid, otherwise a
/// lease-guarded mint from the stored refresh token (DB grant, then the
/// legacy `service_config` key). `Err("ctrader_refresh_in_progress")` when
/// another request holds the lease.
pub async fn load_user_ctrader_access_token<U: Upstream + ?Sized, B: CtraderBroker + ?Sized>(
    upstream: &U,
    broker: &B,
    client_id: &str,
    client_secret: &str,
    user_id: &str,
    force_mint: bool,
    now_ms: i64,
) -> Result<Option<ConnectedAccess>, String> {
    let mut stored = upstream.ctrader_token_row(user_id).await?;
    if !force_mint && cache_is_valid(stored.as_ref(), now_ms) {
        let (default_account_id, default_is_demo) = row_defaults(stored.as_ref());
        return Ok(Some(ConnectedAccess {
            access_token: cached_access(stored.as_ref()),
            default_account_id,
            default_is_demo,
        }));
    }

    let lease_acquired = upstream.set_refresh_lease(user_id, true).await?;
    if !lease_acquired {
        return Err("ctrader_refresh_in_progress".to_string());
    }
    let result: Result<Option<ConnectedAccess>, String> = async {
        // Re-read after acquiring the lease: a caller that waited behind
        // another rotation must use the replacement token, not the stale one.
        stored = upstream.ctrader_token_row(user_id).await?;
        if !force_mint && cache_is_valid(stored.as_ref(), now_ms) {
            let (default_account_id, default_is_demo) = row_defaults(stored.as_ref());
            return Ok(Some(ConnectedAccess {
                access_token: cached_access(stored.as_ref()),
                default_account_id,
                default_is_demo,
            }));
        }
        let (default_account_id, default_is_demo) = row_defaults(stored.as_ref());
        let mut refresh_token = stored
            .as_ref()
            .and_then(|r| r.get("refresh_token"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if refresh_token.is_empty() {
            refresh_token = upstream.legacy_refresh_token(user_id).await?;
        }
        if refresh_token.is_empty() {
            return Ok(None);
        }
        let minted = broker
            .mint(&refresh_token, client_id, client_secret)
            .await?;
        let Some(new_refresh) = minted.refresh_token.clone() else {
            return Err("cTrader did not return a replacement refresh token.".to_string());
        };
        upstream
            .persist_rotated_token(&PersistTokenArgs {
                user_id: user_id.to_string(),
                new_refresh_token: new_refresh,
                previous_token: Some(refresh_token),
                new_access_token: Some(minted.access_token.clone()),
                access_token_expires_at: Some(crate::ctrader::iso_from_ms(
                    now_ms + minted.expires_in_seconds * 1000,
                )),
            })
            .await?;
        Ok(Some(ConnectedAccess {
            access_token: minted.access_token,
            default_account_id,
            default_is_demo,
        }))
    }
    .await;
    // Release in `finally` semantics — a stuck lease blocks all trading.
    let _ = upstream.set_refresh_lease(user_id, false).await;
    result
}

/// Attribution context for trade responses (fail-open, never throws).
#[derive(Debug, Clone, Default)]
pub struct PortfolioContext {
    /// First live binding's portfolio id, if any.
    pub portfolio_id: Option<String>,
    /// First live binding's name.
    pub portfolio_name: Option<String>,
    /// Every live binding (length > 1 = collision to surface).
    pub portfolio_ids: Vec<String>,
    /// `true` when a portfolio binds but its locks row could not be read.
    pub locks_unchecked: bool,
    /// Parsed locks, when read.
    pub locks: Option<PortfolioLocks>,
}

/// Resolve portfolio context for an account (port of `resolvePortfolioContext`).
pub async fn resolve_portfolio_context<U: Upstream + ?Sized>(
    upstream: &U,
    user_id: Option<&str>,
    account_id: i64,
) -> PortfolioContext {
    let Some(user_id) = user_id else {
        return PortfolioContext::default();
    };
    let rows = match upstream.portfolio_rows(user_id).await {
        Ok(Some(rows)) => rows,
        _ => {
            return PortfolioContext {
                locks_unchecked: true,
                ..PortfolioContext::default()
            }
        }
    };
    let bindings: Vec<PortfolioBinding> =
        crate::trading_locks::match_portfolios_for_account(&rows, account_id)
            .into_iter()
            .filter(|b| !b.is_archived)
            .collect();
    let Some(first) = bindings.first() else {
        return PortfolioContext::default();
    };
    match upstream.portfolio_locks_strict(user_id, &first.id).await {
        Ok(raw) => PortfolioContext {
            portfolio_id: Some(first.id.clone()),
            portfolio_name: first.name.clone(),
            portfolio_ids: bindings.iter().map(|b| b.id.clone()).collect(),
            locks_unchecked: false,
            locks: raw.and_then(|v| serde_json::from_value(v).ok()),
        },
        Err(_) => PortfolioContext {
            portfolio_id: Some(first.id.clone()),
            portfolio_name: first.name.clone(),
            portfolio_ids: bindings.iter().map(|b| b.id.clone()).collect(),
            locks_unchecked: true,
            locks: None,
        },
    }
}

/// Full discovery payload for `get_portfolios` (bindings + lock summaries).
pub async fn list_portfolio_details<U: Upstream + ?Sized>(
    upstream: &U,
    user_id: &str,
    now_ms: i64,
) -> Vec<Value> {
    let Ok(Some(rows)) = upstream.portfolio_rows(user_id).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows
        .iter()
        .filter(|r| r.get("id").is_some_and(|v| !v.is_null()))
        .filter(|r| r.get("is_archived").and_then(Value::as_bool) != Some(true))
    {
        let id = crate::ctrader::js_number(row.get("id"));
        let id_string = match row.get("id") {
            Some(Value::String(s)) => s.clone(),
            _ => (id as i64).to_string(),
        };
        let linked: Vec<String> = row
            .get("accounts")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter(|a| {
                        a.get("provider").and_then(Value::as_str) == Some("ctrader")
                            && a.get("externalAccountId").is_some_and(|v| !v.is_null())
                    })
                    .map(|a| match a.get("externalAccountId") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Number(n)) => n.to_string(),
                        _ => String::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let locks_summary = match upstream.portfolio_locks_strict(user_id, &id_string).await {
            Ok(Some(raw)) => serde_json::from_value::<PortfolioLocks>(raw)
                .ok()
                .map(|locks| lock_summary(&locks, now_ms)),
            _ => None,
        };
        out.push(json!({
            "id": id_string,
            "name": row.get("name").and_then(Value::as_str),
            "isDefault": row.get("is_default").and_then(Value::as_bool) == Some(true),
            "isArchived": false,
            "createdAt": row.get("created_at").and_then(Value::as_str),
            "linkedCtraderAccountIds": linked,
            "locks": locks_summary,
        }));
    }
    out
}

fn lock_summary(locks: &PortfolioLocks, now_ms: i64) -> Value {
    let effective = normalize_locks(locks, now_ms);
    let pair = effective.pair_whitelist.as_ref();
    let max_trades = effective.max_trades.as_ref();
    let lot = effective.lot_guard.as_ref();
    json!({
        "pairWhitelist": {
            "active": is_rule_active(pair.is_some_and(|r| r.enabled), pair.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
            "symbolIds": pair.map_or_else(Vec::new, |r| r.symbol_ids.clone()),
            "cooldownMsRemaining": cooldown_ms_remaining(pair.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
        },
        "maxTrades": {
            "active": is_rule_active(max_trades.is_some_and(|r| r.enabled), max_trades.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
            "maxPerDay": max_trades.and_then(|r| {
                if r.max_per_day.is_finite() { Some(r.max_per_day.floor().max(1.0) as i64) } else { None }
            }),
            "cooldownMsRemaining": cooldown_ms_remaining(max_trades.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
        },
        "lotGuard": {
            "active": is_rule_active(lot.is_some_and(|r| r.enabled), lot.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
            "minLots": lot.and_then(|r| if r.min_lots.is_some_and(f64::is_finite) { r.min_lots } else { None }),
            "maxLots": lot.and_then(|r| if r.max_lots.is_some_and(f64::is_finite) { r.max_lots } else { None }),
            "cooldownMsRemaining": cooldown_ms_remaining(lot.and_then(|r| r.unlock_requested_at.as_deref()), now_ms),
        },
    })
}
