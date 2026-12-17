//! Read actions: account summary, browser proxy, positions/orders
//! (split from `ctrader_trade_actions`).

use std::collections::BTreeMap;

use axum::response::Response;
use serde_json::{json, Value};

use crate::ctrader::{int_or_float, iso_from_ms, js_number, pt, BROWSER_PROXY_PAYLOAD_TYPES};
use crate::ctrader_broker::SharedSession;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::{account_value, js_string, now_ms};
use crate::handlers::json_response;
use crate::state::AppState;

pub(crate) async fn account_summary(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
) -> Result<Response, String> {
    let trader_res = session
        .send(
            pt::TRADER_REQ,
            json!({ "ctidTraderAccountId": account_value(ctx) }),
        )
        .await?;
    let trader = trader_res
        .get("trader")
        .cloned()
        .unwrap_or_else(|| trader_res.clone());
    let to_units = |v: Option<&Value>| -> Value {
        let n = js_number(v);
        if v.is_none() || v == Some(&Value::Null) || !n.is_finite() {
            Value::Null
        } else {
            json!(n / 100.0)
        }
    };
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "accountId": account_value(ctx),
            "isDemo": ctx.is_demo,
            "balance": to_units(trader.get("balance")),
            "equity": to_units(trader.get("equity")),
            "margin": to_units(trader.get("margin")),
            "depositAssetId": trader.get("depositAssetId").filter(|v| !v.is_null())
                .map(|v| int_or_float(js_number(Some(v)))),
            "swapFree": trader.get("swapFree").and_then(Value::as_bool) == Some(true),
            "traderLogin": trader.get("traderLogin").filter(|v| !v.is_null())
                .map(|v| int_or_float(js_number(Some(v)))),
            "broker": trader.get("brokerName").and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| trader.get("brokerTitleShort").and_then(Value::as_str)),
        }),
    ))
}

pub(crate) async fn proxy(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    if !ctx.is_browser_session {
        ctx.audit_log(state, 403).await;
        return Ok(json_response(
            403,
            json!({ "error": "A signed-in web session is required for proxy requests." }),
        ));
    }
    let payload_type_f = js_number(body.get("payloadType"));
    let payload_type = payload_type_f as i64;
    if !BROWSER_PROXY_PAYLOAD_TYPES.contains(&payload_type) {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(
            400,
            json!({
                "error": "unsupported_browser_operation",
                "message": "This cTrader view is not available in the web terminal yet. Your account is still connected.",
                "reason": "Unsupported cTrader browser operation.",
                "payloadType": payload_type_f,
            }),
        ));
    }
    let Some(payload_obj) = body.get("payload").filter(|p| p.is_object()) else {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(
            400,
            json!({ "error": "A cTrader payload object is required." }),
        ));
    };
    let mut payload = payload_obj.as_object().cloned().unwrap_or_default();
    payload.remove("clientId");
    payload.remove("clientSecret");
    payload.remove("accessToken");
    payload.insert("ctidTraderAccountId".to_string(), account_value(ctx));
    if payload_type == pt::GET_CTID_PROFILE_BY_TOKEN_REQ {
        payload.insert("accessToken".to_string(), json!(ctx.access_token));
    }
    let result = session.send(payload_type, Value::Object(payload)).await?;
    ctx.audit_log(state, 200).await;
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "accountId": account_value(ctx),
            "isDemo": ctx.is_demo,
            "result": result,
        }),
    ))
}

pub(crate) async fn read_positions(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
) -> Result<Response, String> {
    let reconcile = session
        .send(
            pt::RECONCILE_REQ,
            json!({ "ctidTraderAccountId": account_value(ctx) }),
        )
        .await?;
    let raw_positions = reconcile
        .get("position")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let raw_orders = reconcile
        .get("order")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut positions: Vec<Value> = raw_positions
        .iter()
        .map(|pos| {
            let trade_data = pos.get("tradeData").unwrap_or(pos);
            let num = |v: Option<&Value>, data_fallback: Option<&Value>| -> f64 {
                let n = js_number(v);
                if n != 0.0 || v.is_some() { n } else { js_number(data_fallback) }
            };
            let open_ts = trade_data
                .get("openTimestamp")
                .map(|v| js_number(Some(v)))
                .filter(|n| n.is_finite())
                .unwrap_or_else(|| now_ms() as f64);
            json!({
                "positionId": int_or_float(js_number(pos.get("positionId"))),
                "symbol": trade_data.get("symbolName").and_then(Value::as_str)
                    .or_else(|| trade_data.get("symbol").and_then(Value::as_str))
                    .map_or_else(|| js_string(trade_data.get("symbolId")), ToString::to_string),
                "symbolId": int_or_float(js_number(trade_data.get("symbolId"))),
                "volumeLots": js_number(trade_data.get("volume")) / 10_000_000.0,
                "tradeSide": if js_number(trade_data.get("tradeSide")) == 1.0 { "buy" } else { "sell" },
                "openPrice": num(pos.get("price"), trade_data.get("openPrice")),
                "currentPrice": js_number(pos.get("currentPrice")),
                "profit": js_number(pos.get("profit")) / 100.0,
                "stopLoss": pos.get("stopLoss").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
                "takeProfit": pos.get("takeProfit").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
                "openTimestamp": iso_from_ms(open_ts as i64),
            })
        })
        .collect();

    let mut symbol_names: BTreeMap<String, String> = BTreeMap::new();
    let mut symbol_ids: Vec<i64> = Vec::new();
    for pos in &raw_positions {
        let id = js_number(pos.get("tradeData").unwrap_or(pos).get("symbolId"));
        if id.is_finite() && id > 0.0 && !symbol_ids.contains(&(id as i64)) {
            symbol_ids.push(id as i64);
        }
    }
    for ord in &raw_orders {
        let id = js_number(ord.get("symbolId"));
        if id.is_finite() && id > 0.0 && !symbol_ids.contains(&(id as i64)) {
            symbol_ids.push(id as i64);
        }
    }

    let mut digits_by_id: BTreeMap<i64, i64> = BTreeMap::new();
    if !symbol_ids.is_empty() {
        let symbol_meta = session
            .send(
                pt::SYMBOLS_LIST_REQ,
                json!({ "ctidTraderAccountId": account_value(ctx) }),
            )
            .await
            .ok()
            .and_then(|res| res.get("symbol").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        for sym in &symbol_meta {
            let id = js_number(sym.get("symbolId")) as i64;
            if symbol_ids.contains(&id) {
                let name = sym
                    .get("symbolName")
                    .and_then(Value::as_str)
                    .or_else(|| sym.get("displayName").and_then(Value::as_str))
                    .unwrap_or_default()
                    .to_string();
                symbol_names.insert(id.to_string(), name);
            }
            let digits = js_number(sym.get("digits"));
            if digits.is_finite() && digits > 0.0 {
                digits_by_id.insert(id, digits as i64);
            }
        }

        // Live mid snapshot (1.4s window over the event channel, TS parity).
        if let Some(mut rx) = session.subscribe_events() {
            let mut mids: BTreeMap<i64, f64> = BTreeMap::new();
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1400);
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok((payload_type, payload))) => {
                        if payload_type != pt::SPOT_EVENT {
                            continue;
                        }
                        let id = js_number(payload.get("symbolId")) as i64;
                        let digits = digits_by_id.get(&id).copied().unwrap_or_else(|| {
                            let name = symbol_names
                                .get(&id.to_string())
                                .cloned()
                                .unwrap_or_default();
                            let lower = name.to_ascii_lowercase();
                            if lower.ends_with("jpy")
                                || lower.ends_with("nzd")
                                || lower.ends_with("huf")
                            {
                                3
                            } else {
                                5
                            }
                        });
                        let scale = 10f64.powi(digits as i32);
                        let bid = js_number(payload.get("bid"));
                        let ask = js_number(payload.get("ask"));
                        if bid.is_finite() && ask.is_finite() && bid > 0.0 && ask > 0.0 {
                            mids.insert(id, (bid + ask) / (2.0 * scale));
                        }
                    }
                    Ok(Err(_)) | Err(_) => break,
                }
            }
            for pos in &mut positions {
                let id = js_number(pos.get("symbolId")) as i64;
                if let Some(mid) = mids.get(&id).copied().filter(|v| *v > 0.0) {
                    if let Value::Object(obj) = pos {
                        obj.insert("currentPrice".to_string(), json!(mid));
                    }
                }
            }
        }

        for pos in &mut positions {
            let profit = js_number(pos.get("profit"));
            let current = js_number(pos.get("currentPrice"));
            let open_price = js_number(pos.get("openPrice"));
            if (profit == 0.0 || profit.abs() < 1e-9) && current > 0.0 && open_price > 0.0 {
                let side = pos
                    .get("tradeSide")
                    .and_then(Value::as_str)
                    .unwrap_or("sell");
                let dir = if side == "buy" { 1.0 } else { -1.0 };
                let units = js_number(pos.get("volumeLots")) * 100_000.0;
                let id = js_number(pos.get("symbolId")) as i64;
                let name = symbol_names
                    .get(&id.to_string())
                    .cloned()
                    .unwrap_or_else(|| js_string(pos.get("symbol")));
                let estimated = (current - open_price) * dir * units;
                if let Value::Object(obj) = pos {
                    obj.insert("profit".to_string(), json!(estimated));
                    obj.insert("profitEstimated".to_string(), json!(true));
                    if name.len() >= 6 {
                        obj.insert("profitCurrency".to_string(), json!(&name[3..6]));
                    }
                }
            }
        }
    }

    let orders: Vec<Value> = raw_orders
        .iter()
        .map(|ord| {
            let order_type = js_number(ord.get("orderType"));
            json!({
                "orderId": int_or_float(js_number(ord.get("orderId"))),
                "symbol": ord.get("symbolName").and_then(Value::as_str)
                    .or_else(|| ord.get("symbol").and_then(Value::as_str))
                    .map_or_else(|| js_string(ord.get("symbolId")), ToString::to_string),
                "symbolId": int_or_float(js_number(ord.get("symbolId"))),
                "volumeLots": js_number(ord.get("volume")) / 10_000_000.0,
                "tradeSide": if js_number(ord.get("tradeSide")) == 1.0 { "buy" } else { "sell" },
                "orderType": match order_type as i64 {
                    1 => "market",
                    2 => "limit",
                    3 => "stop",
                    _ => "stop_limit",
                },
                "limitPrice": ord.get("limitPrice").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
                "stopPrice": ord.get("stopPrice").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
                "stopLoss": ord.get("stopLoss").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
                "takeProfit": ord.get("takeProfit").filter(|v| !v.is_null() && js_number(Some(v)) != 0.0)
                    .map(|v| json!(js_number(Some(v)))),
            })
        })
        .collect();

    ctx.audit_log(state, 200).await;
    let mut body = json!({
        "ok": true,
        "accountId": account_value(ctx),
        "isDemo": ctx.is_demo,
        "positions": positions,
        "orders": orders,
    });
    if !symbol_names.is_empty() {
        if let Value::Object(obj) = &mut body {
            obj.insert(
                "symbolNames".to_string(),
                Value::Object(
                    symbol_names
                        .into_iter()
                        .map(|(k, v)| (k, json!(v)))
                        .collect(),
                ),
            );
        }
    }
    Ok(json_response(200, body))
}
