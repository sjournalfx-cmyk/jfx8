//! `open` action: symbol resolution, trading-lock gate, idempotency,
//! new-order submission (split from `ctrader_trade_actions`).

use axum::response::Response;
use serde_json::{json, Value};

use crate::apikeys::{
    hash_order_params, resolve_symbol_id, suggest_symbols, BrokerSymbol, OrderParams,
};
use crate::ctrader::{first_truthy_number, int_or_float, js_number, pt, to_volume_cents};
use crate::ctrader_broker::SharedSession;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::{
    account_value, context_warnings, idempotency_key, js_string, portfolio_fields,
    record_agent_mark, str_field, truthy_present,
};
use crate::handlers::json_response;
use crate::state::AppState;
use crate::trading_locks::to_lots;
use crate::upstream::IdempotencyStoreArgs;

pub(crate) async fn open_order(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    action: &str,
    body_in: &Value,
) -> Result<Response, String> {
    let mut owned_body;
    let body: &Value = if (action == "buy" || action == "sell")
        && body_in.get("side").is_none()
        && body_in.get("tradeSide").is_none()
    {
        owned_body = body_in.clone();
        if let Value::Object(obj) = &mut owned_body {
            obj.insert("side".to_string(), json!(action));
        }
        &owned_body
    } else {
        body_in
    };

    let raw_symbol = ["symbol", "pair", "instrument", "ticker"]
        .iter()
        .map(|k| js_string(body.get(*k)))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let mut symbol_id = js_number(body.get("symbolId"));

    if (symbol_id == 0.0 || !symbol_id.is_finite()) && !raw_symbol.is_empty() {
        let symbols_res = session
            .send(
                pt::SYMBOLS_LIST_REQ,
                json!({ "ctidTraderAccountId": account_value(ctx) }),
            )
            .await?;
        let symbols_list = symbols_res
            .get("symbol")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let brokers: Vec<BrokerSymbol> = symbols_list.iter().map(BrokerSymbol::from_json).collect();
        if let Some(resolved) = resolve_symbol_id(&brokers, &raw_symbol) {
            symbol_id = resolved.symbol_id as f64;
        } else {
            let suggestions = suggest_symbols(&brokers, &raw_symbol, 5);
            ctx.audit_log(state, 400).await;
            let mut resp_body = json!({
                "error": format!(
                    "Symbol '{raw_symbol}' not found on account {}",
                    ctx.account_id.map_or_else(String::new, |v| v.to_string())
                ),
            });
            if !suggestions.is_empty() {
                if let Value::Object(obj) = &mut resp_body {
                    obj.insert("suggestions".to_string(), json!(suggestions));
                }
            }
            return Ok(json_response(400, resp_body));
        }
    }
    if !symbol_id.is_finite() || symbol_id == 0.0 {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(
            400,
            json!({ "error": "Missing symbol or symbolId" }),
        ));
    }

    let volume_lots_for_locks = {
        let raw = body
            .get("volume")
            .filter(|v| !v.is_null())
            .or_else(|| body.get("volumeLots").filter(|v| !v.is_null()));
        to_lots(raw.map_or(0.01, |v| js_number(Some(v))))
    };
    let portfolio_ctx = match crate::handlers::ctrader_trade_open_locks::check_trading_locks(
        state,
        ctx,
        session,
        symbol_id,
        volume_lots_for_locks,
    )
    .await
    {
        Ok(ctx_opt) => ctx_opt,
        Err(resp) => return Ok(resp),
    };

    // ---- side/type/volume (TS parity quirks preserved) ----
    let raw_side_full = str_field(body, &["side", "tradeSide"]);
    let raw_side = if raw_side_full.is_empty() {
        "buy".to_string()
    } else {
        raw_side_full.to_ascii_lowercase()
    };
    let trade_side: i64 = if raw_side == "sell" { 2 } else { 1 };
    let raw_type = str_field(body, &["orderType"]).to_ascii_lowercase();
    let order_type: i64 = match raw_type.as_str() {
        "limit" => 2,
        "stop" => 3,
        "stop_limit" => 4,
        _ => 1,
    };
    let volume_lots = {
        let n = first_truthy_number(&[body.get("volume"), body.get("volumeLots")]);
        if n == 0.0 {
            0.01
        } else {
            n
        }
    };
    let volume_cents = to_volume_cents(volume_lots)?;

    // ---- idempotency (duplicate-order prevention) ----
    let idem_key = idempotency_key(ctx, body);
    let params_hash = hash_order_params(&OrderParams {
        account_id: ctx.account_id.unwrap_or_default(),
        symbol_id: symbol_id as i64,
        side: raw_side.clone(),
        order_type,
        volume_cents,
        limit_price: body
            .get("limitPrice")
            .filter(|v| !v.is_null())
            .map(|v| js_number(Some(v))),
        stop_price: body
            .get("stopPrice")
            .filter(|v| !v.is_null())
            .map(|v| js_number(Some(v))),
        stop_loss: body
            .get("stopLoss")
            .filter(|v| !v.is_null())
            .map(|v| js_number(Some(v))),
        take_profit: body
            .get("takeProfit")
            .filter(|v| !v.is_null())
            .map(|v| js_number(Some(v))),
    });
    if ctx.key_id.is_some() {
        if idem_key.is_empty() {
            ctx.audit_log(state, 400).await;
            return Ok(json_response(
                400,
                json!({
                    "error": "idempotency_key_required",
                    "message": "Send a unique Idempotency-Key header (or idempotencyKey body field) with every open order so network retries cannot double-open positions. Reuse the same key only when retrying the identical order.",
                }),
            ));
        }
        if let Some(user_id) = &ctx.authenticated_user_id {
            if let Some(prior) = state.upstream.lookup_idempotency(&idem_key).await {
                let prior_user = js_string(prior.get("user_id"));
                if prior_user == *user_id {
                    let prior_hash = prior
                        .get("params_hash")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let prior_status = prior
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if prior_hash == params_hash && prior_status == "completed" {
                        ctx.audit_log(state, 200).await;
                        let mut replay = prior.get("result").cloned().unwrap_or(json!({}));
                        if let Value::Object(obj) = &mut replay {
                            obj.insert("deduplicated".to_string(), json!(true));
                        }
                        return Ok(json_response(200, replay));
                    }
                    ctx.audit_log(state, 409).await;
                    return Ok(json_response(
                        409,
                        json!({
                            "error": "idempotency_conflict",
                            "message": "This Idempotency-Key was already used for a different order. Generate a fresh key for new orders.",
                        }),
                    ));
                }
            }
        }
    }

    let mut payload = json!({
        "ctidTraderAccountId": account_value(ctx),
        "symbolId": int_or_float(symbol_id),
        "orderType": order_type,
        "tradeSide": trade_side,
        "volume": volume_cents,
    });
    for (key, field) in [
        ("limitPrice", "limitPrice"),
        ("stopPrice", "stopPrice"),
        ("stopLoss", "stopLoss"),
        ("takeProfit", "takeProfit"),
    ] {
        if let Some(n) = truthy_present(body, key) {
            payload[field] = json!(n);
        }
    }
    if let Some(comment) = body.get("comment").filter(|v| !v.is_null()) {
        let text = js_string(Some(comment));
        if !text.is_empty() {
            payload["comment"] = json!(text);
        }
    }

    let result = session.send(pt::NEW_ORDER_REQ, payload).await?;
    record_agent_mark(
        state,
        ctx,
        "open",
        None,
        result.get("orderId"),
        if raw_symbol.is_empty() {
            None
        } else {
            Some(&raw_symbol)
        },
        Some(volume_cents),
    )
    .await;

    let mut resp_body = json!({
        "ok": true,
        "message": "Order submitted",
        "accountId": account_value(ctx),
        "isDemo": ctx.is_demo,
    });
    if let Some(pctx) = &portfolio_ctx {
        if let Value::Object(obj) = &mut resp_body {
            obj.extend(portfolio_fields(pctx));
        }
        let warnings = context_warnings(pctx);
        if !warnings.is_empty() {
            if let Value::Object(obj) = &mut resp_body {
                obj.insert("warnings".to_string(), json!(warnings));
            }
        }
    }
    if let Value::Object(obj) = &mut resp_body {
        obj.insert("result".to_string(), result);
    }
    if !idem_key.is_empty() {
        if let Some(user_id) = &ctx.authenticated_user_id {
            state
                .upstream
                .store_idempotency(&IdempotencyStoreArgs {
                    key: idem_key,
                    user_id: user_id.clone(),
                    account_id: ctx.account_id.unwrap_or_default(),
                    params_hash,
                    result: resp_body.clone(),
                })
                .await;
        }
    }
    ctx.audit_log(state, 200).await;
    Ok(json_response(200, resp_body))
}
