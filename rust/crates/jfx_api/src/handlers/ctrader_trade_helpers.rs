//! Shared helpers for the trade action handlers (split out).

use serde_json::{json, Map, Value};

use crate::ctrader::js_number;
use crate::ctrader_token::PortfolioContext;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::state::AppState;

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn account_value(ctx: &TradeCtx) -> Value {
    ctx.account_id.map_or(Value::Null, |id| json!(id))
}

pub(crate) fn js_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn str_field(body: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| {
            body.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| js_string(Some(v)))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
}

pub(crate) async fn record_agent_mark(
    state: &AppState,
    ctx: &TradeCtx,
    action: &str,
    position_id: Option<&Value>,
    order_id: Option<&Value>,
    symbol: Option<&str>,
    volume_cents: Option<i64>,
) {
    let Some(user_id) = &ctx.authenticated_user_id else {
        return;
    };
    let mut row = json!({ "user_id": user_id, "action": action });
    if let Some(v) = position_id.filter(|v| !v.is_null()) {
        if let Value::Object(obj) = &mut row {
            obj.insert("position_id".to_string(), json!(js_string(Some(v))));
        }
    }
    if let Some(v) = order_id.filter(|v| !v.is_null()) {
        if let Value::Object(obj) = &mut row {
            obj.insert("order_id".to_string(), json!(js_string(Some(v))));
        }
    }
    if let Some(symbol) = symbol.filter(|s| !s.is_empty()) {
        if let Value::Object(obj) = &mut row {
            obj.insert("symbol".to_string(), json!(symbol.to_uppercase()));
        }
    }
    if let Some(volume) = volume_cents {
        if let Value::Object(obj) = &mut row {
            obj.insert("volume_cents".to_string(), json!(volume));
        }
    }
    state.upstream.record_agent_mark(&row).await;
}

pub(crate) fn context_warnings(ctx: &PortfolioContext) -> Vec<String> {
    let mut warnings = Vec::new();
    if ctx.portfolio_ids.len() > 1 {
        warnings.push(
            "This broker account is linked to more than one portfolio; limits come from the first match."
                .to_string(),
        );
    }
    if ctx.locks_unchecked {
        warnings.push(
            "Trading-lock rows were unreachable for this request and were NOT enforced."
                .to_string(),
        );
    }
    warnings
}

pub(crate) fn portfolio_fields(ctx: &PortfolioContext) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("portfolioId".to_string(), json!(ctx.portfolio_id));
    fields.insert("portfolioName".to_string(), json!(ctx.portfolio_name));
    if ctx.portfolio_ids.len() > 1 {
        fields.insert("portfolioIds".to_string(), json!(ctx.portfolio_ids));
    }
    fields
}

pub(crate) fn truthy_present(body: &Value, key: &str) -> Option<f64> {
    body.get(key)
        .filter(|v| !v.is_null())
        .map(|v| {
            let n = js_number(Some(v));
            if n != 0.0 && n.is_finite() {
                n
            } else {
                0.0
            }
        })
        .filter(|n| *n != 0.0)
}

pub(crate) fn idempotency_key(ctx: &TradeCtx, body: &Value) -> String {
    if !ctx.idempotency_key_header.is_empty() {
        return ctx.idempotency_key_header.clone();
    }
    js_string(body.get("idempotencyKey")).trim().to_string()
}
