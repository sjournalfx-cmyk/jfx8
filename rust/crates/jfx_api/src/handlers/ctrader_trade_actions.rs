//! Trade dispatch + `get_portfolios` (actions live in sibling modules).

use axum::response::Response;
use serde_json::{json, Value};

use crate::ctrader_broker::SharedSession;
use crate::ctrader_token::list_portfolio_details;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::now_ms;
use crate::handlers::json_response;
use crate::state::AppState;

/// `get_portfolios` (pre-session action in `trade.ts`).
pub async fn get_portfolios(state: &AppState, ctx: &TradeCtx) -> Response {
    let Some(user_id) = &ctx.authenticated_user_id else {
        ctx.audit_log(state, 400).await;
        return json_response(
            400,
            json!({
                "error": "user_context_required",
                "message": "Portfolio listing needs a JFX API key or app session, not a raw broker token.",
            }),
        );
    };
    if !state.config.service_configured() {
        ctx.audit_log(state, 400).await;
        return json_response(
            400,
            json!({
                "error": "user_context_required",
                "message": "Portfolio listing needs a JFX API key or app session, not a raw broker token.",
            }),
        );
    }
    let locks_read = ctx.is_browser_session
        || crate::apikeys::check_scopes(ctx.api_key_scopes.as_deref().unwrap_or(&[]), "locks:read");
    let details = list_portfolio_details(&*state.upstream, user_id, now_ms()).await;
    let portfolios: Vec<Value> = details
        .into_iter()
        .map(|d| {
            if locks_read {
                d
            } else {
                let mut d = d;
                if let Value::Object(obj) = &mut d {
                    obj.insert("locks".to_string(), Value::Null);
                    obj.insert("locksRequired".to_string(), json!("locks:read"));
                }
                d
            }
        })
        .collect();
    ctx.audit_log(state, 200).await;
    json_response(200, json!({ "ok": true, "portfolios": portfolios }))
}

/// Dispatch one authenticated-session action.
pub async fn dispatch(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    action: &str,
    body: &Value,
    is_read_action: bool,
) -> Result<Response, String> {
    match action {
        "account_summary" | "get_trader" => {
            crate::handlers::ctrader_trade_read::account_summary(state, ctx, session).await
        }
        "stream_spots" => {
            crate::handlers::ctrader_trade_stream::stream_spots(state, ctx, session, body).await
        }
        "proxy" => crate::handlers::ctrader_trade_read::proxy(state, ctx, session, body).await,
        "open" | "new_order" | "order" | "buy" | "sell" => {
            crate::handlers::ctrader_trade_open::open_order(state, ctx, session, action, body).await
        }
        "close_all" => crate::handlers::ctrader_trade_manage::close_all(state, ctx, session).await,
        "close" | "close_position" => {
            crate::handlers::ctrader_trade_manage::close_position(state, ctx, session, body).await
        }
        "modify_position" | "modify_sltp" => {
            crate::handlers::ctrader_trade_manage::modify_position(state, ctx, session, body).await
        }
        "modify_order" | "amend_order" => {
            crate::handlers::ctrader_trade_manage::modify_order(state, ctx, session, body).await
        }
        "cancel_order" | "cancel" => {
            crate::handlers::ctrader_trade_manage::cancel_order(state, ctx, session, body).await
        }
        _ if is_read_action => {
            crate::handlers::ctrader_trade_read::read_positions(state, ctx, session).await
        }
        _ => {
            ctx.audit_log(state, 400).await;
            Ok(json_response(
                400,
                json!({ "error": format!("Unknown action '{action}'") }),
            ))
        }
    }
}
