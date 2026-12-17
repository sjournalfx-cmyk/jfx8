//! `stream_spots` SSE action (split from `ctrader_trade_actions`).

use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use futures_util::stream::unfold;
use serde_json::{json, Value};

use crate::ctrader::{js_number, pt};
use crate::ctrader_broker::SharedSession;
use crate::handlers::ctrader_trade::TradeCtx;
use crate::handlers::ctrader_trade_helpers::account_value;
use crate::handlers::json_response;
use crate::state::AppState;

struct SpotStreamState {
    session: SharedSession,
    receiver: Option<tokio::sync::broadcast::Receiver<(i64, Value)>>,
    _sender_keepalive: Option<tokio::sync::broadcast::Sender<(i64, Value)>>,
    symbol_ids: Vec<i64>,
    ready: bool,
    account_id: Option<i64>,
    is_demo: bool,
}

impl Drop for SpotStreamState {
    fn drop(&mut self) {
        self.session.close();
    }
}

pub(crate) async fn stream_spots(
    state: &AppState,
    ctx: &TradeCtx,
    session: &SharedSession,
    body: &Value,
) -> Result<Response, String> {
    if !ctx.is_browser_session {
        ctx.audit_log(state, 403).await;
        return Ok(json_response(
            403,
            json!({ "error": "A signed-in web session is required for spot streaming." }),
        ));
    }
    let mut symbol_ids: Vec<i64> = Vec::new();
    if let Some(list) = body.pointer("/payload/symbolIds").and_then(Value::as_array) {
        for item in list {
            let n = js_number(Some(item));
            if n.is_finite() && n.fract() == 0.0 && n > 0.0 && n <= 9.0e15 {
                let id = n as i64;
                if !symbol_ids.contains(&id) {
                    symbol_ids.push(id);
                }
            }
            if symbol_ids.len() >= 50 {
                break;
            }
        }
    }
    if symbol_ids.is_empty() {
        ctx.audit_log(state, 400).await;
        return Ok(json_response(
            400,
            json!({ "error": "At least one valid symbol id is required." }),
        ));
    }
    session
        .send(
            pt::SUBSCRIBE_SPOTS_REQ,
            json!({
                "ctidTraderAccountId": account_value(ctx),
                "symbolId": symbol_ids,
            }),
        )
        .await?;

    let (receiver, sender_keepalive) = match session.subscribe_events() {
        Some(rx) => (Some(rx), None),
        None => {
            let (tx, rx) = tokio::sync::broadcast::channel(16);
            (Some(rx), Some(tx))
        }
    };
    let initial = SpotStreamState {
        session: Arc::clone(session),
        receiver,
        _sender_keepalive: sender_keepalive,
        symbol_ids,
        ready: false,
        account_id: ctx.account_id,
        is_demo: ctx.is_demo,
    };
    let stream = unfold(initial, |mut st| async move {
        if !st.ready {
            st.ready = true;
            let event = axum::response::sse::Event::default().event("ready").data(
                json!({
                    "accountId": st.account_id,
                    "isDemo": st.is_demo,
                    "symbolIds": st.symbol_ids,
                })
                .to_string(),
            );
            return Some((Ok::<_, std::convert::Infallible>(event), st));
        }
        let recv_fut = async {
            match &mut st.receiver {
                Some(rx) => rx.recv().await,
                None => futures_util::future::pending().await,
            }
        };
        tokio::select! {
            result = recv_fut => {
                match result {
                    Ok((payload_type, payload)) => {
                        if payload_type == pt::SPOT_EVENT {
                            let id = js_number(payload.get("symbolId"));
                            if st.symbol_ids.contains(&(id as i64)) {
                                let event = axum::response::sse::Event::default()
                                    .event("spot")
                                    .data(payload.to_string());
                                return Some((Ok(event), st));
                            }
                        }
                        Some((Ok(axum::response::sse::Event::default().event("keepalive").data("{}")), st))
                    }
                    Err(_) => None,
                }
            }
            () = tokio::time::sleep(std::time::Duration::from_secs(10)) => {
                st.session.heartbeat();
                Some((Ok(axum::response::sse::Event::default().event("keepalive").data("{}")), st))
            }
        }
    });
    ctx.audit_log(state, 200).await;
    let mut resp = axum::response::Sse::new(stream).into_response();
    resp.headers_mut().insert(
        "Cache-Control",
        "no-cache, no-transform".parse().expect("static header"),
    );
    Ok(resp)
}
