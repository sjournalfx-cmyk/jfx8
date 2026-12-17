//! Portfolio binding + today's-open counting (split from `trading_locks`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ctrader_broker::BrokerSession;
use crate::trading_locks::parse_ts_ms;
use crate::trading_locks_eval::{day_key_in_tz, start_of_day_ms, trim_number};

/// One portfolio binding to a broker account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioBinding {
    /// Portfolio id.
    pub id: String,
    /// Portfolio name.
    pub name: Option<String>,
    /// Is the user's default portfolio.
    #[serde(rename = "isDefault")]
    pub is_default: bool,
    /// Is archived.
    #[serde(rename = "isArchived")]
    pub is_archived: bool,
    /// Creation stamp (sort key, oldest first).
    #[serde(rename = "createdAt")]
    pub created_at: Option<String>,
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                trim_number(f)
            } else {
                String::new()
            }
        }
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => String::new(),
    }
}

fn linked_to_account(accounts: &Value, account_id: i64) -> bool {
    accounts.as_array().is_some_and(|list| {
        list.iter().any(|a| {
            a.get("provider").and_then(Value::as_str) == Some("ctrader")
                && a.get("externalAccountId")
                    .is_some_and(|v| !v.is_null() && js_string(v) == account_id.to_string())
        })
    })
}

/// All portfolios bound to a cTrader account, sorted live-before-archived,
/// default first, then oldest. Pure port of `matchPortfoliosForAccount`.
#[must_use]
pub fn match_portfolios_for_account(rows: &[Value], account_id: i64) -> Vec<PortfolioBinding> {
    let mut out: Vec<PortfolioBinding> = Vec::new();
    for row in rows {
        let Some(id) = row.get("id").filter(|v| !v.is_null()) else {
            continue;
        };
        if !linked_to_account(row.get("accounts").unwrap_or(&Value::Null), account_id) {
            continue;
        }
        out.push(PortfolioBinding {
            id: js_string(id),
            name: row
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            is_default: row.get("is_default").and_then(Value::as_bool) == Some(true),
            is_archived: row.get("is_archived").and_then(Value::as_bool) == Some(true),
            created_at: row
                .get("created_at")
                .and_then(Value::as_str)
                .map(ToString::to_string),
        });
    }
    out.sort_by(|a, b| {
        a.is_archived
            .cmp(&b.is_archived)
            .then_with(|| b.is_default.cmp(&a.is_default))
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    out
}

/// Open timestamp (ms) of a broker deal, from any of the nested shapes.
#[must_use]
pub fn deal_open_time(deal: &Value) -> Option<i64> {
    let raw = deal
        .get("closePositionDetail")
        .and_then(|v| v.get("openTimestamp"))
        .or_else(|| deal.get("tradeData").and_then(|v| v.get("openTimestamp")))
        .or_else(|| deal.get("openTimestamp"))?;
    let t = match raw {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => parse_ts_ms(s)? as f64,
        _ => return None,
    };
    if t.is_finite() && t > 0.0 {
        Some(t as i64)
    } else {
        None
    }
}

/// Positions opened today (account scope). `None` when the count cannot be
/// confirmed — callers with an active `maxTrades` rule must block rather
/// than guess zero. Mirrors `countOpensToday` payload types 2124/2133.
pub async fn count_opens_today(
    session: &dyn BrokerSession,
    account_id: i64,
    tz: &str,
    now_ms: i64,
) -> Option<i64> {
    let today = day_key_in_tz(now_ms, Some(tz));
    let (rec, deals_res) = tokio::join!(
        session.send(
            2124,
            serde_json::json!({ "ctidTraderAccountId": account_id })
        ),
        session.send(
            2133,
            serde_json::json!({
                "ctidTraderAccountId": account_id,
                "fromTimestamp": start_of_day_ms(&today, tz, now_ms),
                "toTimestamp": now_ms,
            })
        )
    );
    let rec = rec.ok()?;
    let deals_res = deals_res.ok()?;
    let open_now = rec
        .get("position")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter(|p| {
                    let ts = p.get("tradeData").and_then(|td| td.get("openTimestamp"));
                    let t = match ts {
                        Some(Value::Number(n)) => n.as_f64(),
                        Some(Value::String(s)) => {
                            parse_ts_ms(s).map_or(Some(f64::NAN), |v| Some(v as f64))
                        }
                        _ => None,
                    };
                    t.is_some_and(|v| v.is_finite() && day_key_in_tz(v as i64, Some(tz)) == today)
                })
                .count() as i64
        })
        .unwrap_or(0);
    let opened = deals_res
        .get("deal")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter(|d| deal_open_time(d).is_some_and(|t| day_key_in_tz(t, Some(tz)) == today))
                .count() as i64
        })
        .unwrap_or(0);
    Some(open_now + opened)
}

/// Convert a raw broker/`volume` field to lots (≥500 means units).
#[must_use]
pub fn to_lots(raw_volume: f64) -> f64 {
    if !raw_volume.is_finite() || raw_volume <= 0.0 {
        return 0.01;
    }
    if raw_volume >= 500.0 {
        raw_volume / 100_000.0
    } else {
        raw_volume
    }
}
