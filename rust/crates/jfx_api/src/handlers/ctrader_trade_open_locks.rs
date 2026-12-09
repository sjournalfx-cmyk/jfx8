//! Trading-lock gate for `open` (split from `ctrader_trade_open`).

use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::ctrader_broker::SharedSession;
use crate::ctrader_token::{resolve_portfolio_context, PortfolioContext};
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::{account_value, now_ms};
use crate::handlers::json_response;
use crate::state::AppState;
use crate::trading_locks::{
    count_opens_today, evaluate_locks, is_rule_active, normalize_locks, unlock_ms_remaining,
    LockInput, LockVerdict,
};

pub(crate) async fn check_trading_locks(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    symbol_id: f64,
    volume_lots_for_locks: f64,
) -> Result<Option<PortfolioContext>, Response> {
    // ---- trading locks (new-risk gate; fail-open on infra errors) ----
    if ctx.authenticated_user_id.is_none() || !state.config.service_configured() {
        return Ok(None);
    }
    {
        let user_id = ctx.authenticated_user_id.clone().unwrap_or_default();
        let resolved = resolve_portfolio_context(
            &*state.upstream,
            Some(&user_id),
            ctx.account_id.unwrap_or_default(),
        )
        .await;
        let locks_opt = resolved
            .locks
            .as_ref()
            .map(|l| normalize_locks(l, now_ms()));
        if resolved.portfolio_id.is_some() {
            if let Some(locks) = &locks_opt {
                let mut fills_today: Option<i64> = Some(0);
                let mut tz_owned: Option<String> = None;
                let max_active = locks.max_trades.as_ref().is_some_and(|r| {
                    is_rule_active(r.enabled, r.unlock_requested_at.as_deref(), now_ms())
                });
                if max_active {
                    let tz = state
                        .upstream
                        .user_timezone(&user_id)
                        .await
                        .unwrap_or_else(|_| "Africa/Johannesburg".to_string());
                    fills_today = count_opens_today(
                        &**session,
                        ctx.account_id.unwrap_or_default(),
                        &tz,
                        now_ms(),
                    )
                    .await;
                    tz_owned = Some(tz);
                }
                let verdict = evaluate_locks(
                    Some(locks),
                    &LockInput {
                        symbol_id,
                        volume_lots: volume_lots_for_locks,
                        fills_today,
                        timezone: tz_owned.as_deref(),
                    },
                    now_ms(),
                );
                if let LockVerdict::Blocked {
                    rule,
                    message,
                    reason,
                } = verdict
                {
                    let mut context = Map::new();
                    match rule {
                        "pairWhitelist" => {
                            let ids = locks
                                .pair_whitelist
                                .as_ref()
                                .map_or_else(Vec::new, |r| r.symbol_ids.clone());
                            context.insert("allowedSymbolIds".to_string(), json!(ids));
                        }
                        "maxTrades" => {
                            if fills_today.is_none() {
                                context.insert("reason".to_string(), json!("count_unavailable"));
                            } else {
                                let max = locks.max_trades.as_ref().map_or(1.0, |r| {
                                    if r.max_per_day.is_finite() && r.max_per_day > 0.0 {
                                        r.max_per_day
                                    } else {
                                        1.0
                                    }
                                });
                                context.insert(
                                    "maxPerDay".to_string(),
                                    json!(max.floor().max(1.0) as i64),
                                );
                                context.insert("fillsToday".to_string(), json!(fills_today));
                            }
                        }
                        _ => {
                            if let Some(guard) = &locks.lot_guard {
                                if let Some(min) = guard.min_lots {
                                    context.insert("minLots".to_string(), json!(min));
                                }
                                if let Some(max) = guard.max_lots {
                                    context.insert("maxLots".to_string(), json!(max));
                                }
                            }
                            context.insert("volumeLots".to_string(), json!(volume_lots_for_locks));
                        }
                    }
                    let _ = reason;
                    let cooldown = match rule {
                        "pairWhitelist" => locks
                            .pair_whitelist
                            .as_ref()
                            .and_then(|r| r.unlock_requested_at.as_deref()),
                        "maxTrades" => locks
                            .max_trades
                            .as_ref()
                            .and_then(|r| r.unlock_requested_at.as_deref()),
                        _ => locks
                            .lot_guard
                            .as_ref()
                            .and_then(|r| r.unlock_requested_at.as_deref()),
                    };
                    let cooldown_ms = unlock_ms_remaining(cooldown, now_ms()).max(0);
                    state
                        .upstream
                        .record_lock_block(
                            &user_id,
                            &resolved.portfolio_id.clone().unwrap_or_default(),
                            rule,
                        )
                        .await;
                    ctx.audit_log(state, 403).await;
                    let mut resp_body = json!({
                        "ok": false,
                        "error": "locked_by_rule",
                        "rule": rule,
                        "message": message,
                        "portfolioId": resolved.portfolio_id,
                        "portfolioName": resolved.portfolio_name,
                        "accountId": account_value(ctx),
                        "isDemo": ctx.is_demo,
                        "context": Value::Object(context),
                    });
                    if cooldown_ms > 0 {
                        if let Value::Object(obj) = &mut resp_body {
                            obj.insert("cooldownMsRemaining".to_string(), json!(cooldown_ms));
                        }
                    }
                    return Err(json_response(403, resp_body));
                }
            }
        }
        Ok(Some(resolved))
    }
}
