//! Manage actions: close / close-all / modify SL-TP / modify order /
//! cancel (split from `ctrader_trade_actions`). Never lock-gated.

use axum::response::Response;
use serde_json::{json, Value};

use crate::ctrader::{first_truthy_number, int_or_float, js_number, pt, to_volume_cents};
use crate::ctrader_broker::SharedSession;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::{account_value, record_agent_mark, truthy_present};
use crate::handlers::json_response;
use crate::state::AppState;

pub(crate) async fn close_all(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
) -> Result<Response, String> {
    let rec = session
        .send(
            pt::RECONCILE_REQ,
            json!({ "ctidTraderAccountId": account_value(ctx) }),
        )
        .await?;
    let positions = rec
        .get("position")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut closed: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    for pos in &positions {
        let pid = js_number(pos.get("positionId"));
        let vol = {
            let from_data = pos.get("tradeData").and_then(|td| td.get("volume"));
            let n = js_number(from_data.or_else(|| pos.get("volume")));
            if n == 0.0 {
                10_000_000.0
            } else {
                n
            }
        };
        match session
            .send(
                pt::CLOSE_POSITION_REQ,
                json!({
                    "ctidTraderAccountId": account_value(ctx),
                    "positionId": pid,
                    "volume": vol,
                }),
            )
            .await
        {
            Ok(result) => closed.push(json!({
                "positionId": pid, "volume": vol, "result": result,
            })),
            Err(err) => errors.push(json!({ "positionId": pid, "error": err })),
        }
    }
    for entry in &closed {
        let pid = entry.get("positionId").cloned();
        let vol = entry.get("volume").map(|v| js_number(Some(v)) as i64);
        record_agent_mark(state, ctx, "close_all", pid.as_ref(), None, None, vol).await;
    }
    ctx.audit_log(state, 200).await;
    let count = closed.len();
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "message": format!("Closed {count} position(s)"),
            "closedCount": count,
            "closed": closed,
            "errors": errors,
        }),
    ))
}

pub(crate) async fn close_position(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    let position_id = js_number(body.get("positionId"));
    if position_id == 0.0 || !position_id.is_finite() {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(400, json!({ "error": "Missing positionId" })));
    }
    let volume_cents: i64 = if body.get("volume").is_some_and(|v| !v.is_null())
        || body.get("volumeLots").is_some_and(|v| !v.is_null())
    {
        let n = first_truthy_number(&[body.get("volume"), body.get("volumeLots")]);
        to_volume_cents(n)?
    } else {
        let rec = session
            .send(
                pt::RECONCILE_REQ,
                json!({ "ctidTraderAccountId": account_value(ctx) }),
            )
            .await?;
        let list = rec
            .get("position")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let found = list
            .iter()
            .find(|p| js_number(p.get("positionId")) == position_id);
        found.map_or(10_000_000, |pos| {
            let n = js_number(
                pos.get("tradeData")
                    .and_then(|td| td.get("volume"))
                    .or_else(|| pos.get("volume")),
            );
            if n == 0.0 {
                10_000_000
            } else {
                n as i64
            }
        })
    };
    let result = session
        .send(
            pt::CLOSE_POSITION_REQ,
            json!({
                "ctidTraderAccountId": account_value(ctx),
                "positionId": int_or_float(position_id),
                "volume": volume_cents,
            }),
        )
        .await?;
    record_agent_mark(
        state,
        ctx,
        "close",
        Some(&json!(position_id)),
        None,
        None,
        Some(volume_cents),
    )
    .await;
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({ "ok": true, "message": "Position closed", "result": result }),
    ))
}

pub(crate) async fn modify_position(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    let position_id = js_number(body.get("positionId"));
    if position_id == 0.0 || !position_id.is_finite() {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(400, json!({ "error": "Missing positionId" })));
    }
    let mut payload = json!({
        "ctidTraderAccountId": account_value(ctx),
        "positionId": int_or_float(position_id),
        "guaranteedStopLoss": false,
    });
    if body.get("stopLoss").is_some() {
        payload["stopLoss"] = json!(js_number(body.get("stopLoss")));
    }
    if body.get("takeProfit").is_some() {
        payload["takeProfit"] = json!(js_number(body.get("takeProfit")));
    }
    let result = session.send(pt::AMEND_POSITION_SLTP_REQ, payload).await?;
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({ "ok": true, "message": "Position SL/TP modified", "result": result }),
    ))
}

pub(crate) async fn modify_order(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    let order_id = js_number(body.get("orderId"));
    if order_id == 0.0 || !order_id.is_finite() {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(400, json!({ "error": "Missing orderId" })));
    }
    let mut payload = json!({
        "ctidTraderAccountId": account_value(ctx),
        "orderId": int_or_float(order_id),
    });
    let volume_n = first_truthy_number(&[body.get("volume"), body.get("volumeLots")]);
    if volume_n != 0.0 {
        payload["volume"] = json!(to_volume_cents(volume_n)?);
    }
    if let Some(n) = truthy_present(body, "limitPrice") {
        payload["limitPrice"] = json!(n);
    }
    if let Some(n) = truthy_present(body, "stopPrice") {
        payload["stopPrice"] = json!(n);
    }
    if body.get("stopLoss").is_some() {
        payload["stopLoss"] = json!(js_number(body.get("stopLoss")));
    }
    if body.get("takeProfit").is_some() {
        payload["takeProfit"] = json!(js_number(body.get("takeProfit")));
    }
    let result = session.send(pt::AMEND_ORDER_REQ, payload).await?;
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({ "ok": true, "message": "Pending order modified", "result": result }),
    ))
}

pub(crate) async fn cancel_order(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    let order_id = js_number(body.get("orderId"));
    if order_id == 0.0 || !order_id.is_finite() {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(400, json!({ "error": "Missing orderId" })));
    }
    let result = session
        .send(
            pt::CANCEL_ORDER_REQ,
            json!({
                "ctidTraderAccountId": account_value(ctx),
                "orderId": int_or_float(order_id),
            }),
        )
        .await?;
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({ "ok": true, "message": "Pending order cancelled", "result": result }),
    ))
}
