//! `/api/ctrader/trade` (`api/ctrader/trade.ts`, 1556 LOC).
//!
//! One dispatcher for every broker action: three-tier auth (browser session
//! → JFX PAT → raw cTrader token), demo/live-aware account resolution with
//! self-heal, token re-mint on `ACCESS_TOKEN` errors, then the action
//! handlers in `ctrader_trade_actions`. Delegates `action=candles|logout`
//! to the Phase 2a handlers (TS does the same since the 12-function cap).
//!
//! SAFETY: this places real trades. All broker I/O goes through the
//! `CtraderBroker` trait; tests inject `MockCtraderBroker`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::ctrader::{
    api_key_error, choose_ctrader_account, extract_raw_api_key, find_alt_account_for_host,
    int_or_float, js_number, parse_is_demo,
};
use crate::handlers::ctrader_trade_actions as actions;
use crate::handlers::ctrader_trade_auth::authenticate;
use crate::handlers::ctrader_trade_flow::{
    open_main_session, outer_error, probe_accounts, RemintState,
};
use crate::handlers::{header_pairs, json_response, parse_query, query_get};
use crate::state::AppState;

/// Per-request context shared with the action handlers.
#[derive(Debug, Clone)]
pub struct TradeCtx {
    /// Resolved broker account id (after probe/self-heal).
    pub account_id: Option<i64>,
    /// Demo host selector.
    pub is_demo: bool,
    /// Verified user id (browser or PAT), `None` for raw-token calls.
    pub authenticated_user_id: Option<String>,
    /// API key id (PAT calls only).
    pub key_id: Option<String>,
    /// API key scopes (PAT calls only).
    pub api_key_scopes: Option<Vec<String>>,
    /// Signed-in web session (vs PAT/raw token).
    pub is_browser_session: bool,
    /// Broker credentials (plain `CTRADER_CLIENT_ID` for trade, TS parity).
    pub client_id: String,
    /// Broker client secret.
    pub client_secret: String,
    /// Request start (audit durations).
    pub start_ms: i64,
    /// HTTP method string (audit rows).
    pub method: String,
    /// User-Agent header.
    pub user_agent: String,
    /// Caller-supplied `Idempotency-Key` header (empty when absent).
    pub idempotency_key_header: String,
    /// Resolved access token (profile-proxy payload only; never returned).
    pub access_token: String,
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn api_error_response(status: u16, body: Value) -> Response {
    json_response(status, body)
}

/// Trade handler entrypoint (any method; TS handles OPTIONS itself).
pub async fn trade(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let mut resp = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        trade_inner(&state, method, &headers, &uri, &body).await
    };
    for (name, value) in [
        ("Access-Control-Allow-Origin", "*"),
        (
            "Access-Control-Allow-Methods",
            "GET, POST, PATCH, DELETE, OPTIONS",
        ),
        (
            "Access-Control-Allow-Headers",
            "Content-Type, Authorization, X-API-Key, X-Access-Token, Idempotency-Key",
        ),
    ] {
        resp.headers_mut().insert(
            name.parse::<axum::http::HeaderName>()
                .expect("static header name"),
            value.parse().expect("static header value"),
        );
    }
    resp
}

async fn trade_inner(
    state: &AppState,
    method: Method,
    headers: &HeaderMap,
    uri: &Uri,
    raw_body: &[u8],
) -> Response {
    let config = &state.config;
    if config.ctrader_client_id.is_empty() || config.ctrader_client_secret.is_empty() {
        return json_response(
            503,
            json!({ "error": "cTrader credentials not configured on server" }),
        );
    }
    let query = parse_query(uri.query().unwrap_or_default());
    let query_action = query_get(&query, "action").unwrap_or_default().to_string();

    // Public secret-free diagnostic (TS `diag_app`).
    if query_action.eq_ignore_ascii_case("diag_app") {
        return crate::handlers::ctrader_trade_flow::diag_app(state).await;
    }

    // Candles sub-route by query action (TS dispatches before body parsing).
    if query_action.eq_ignore_ascii_case("candles") {
        return crate::handlers::agent_candles::agent_candles(
            State(state.clone()),
            headers.clone(),
            uri.clone(),
        )
        .await;
    }

    let body: Value = if raw_body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(raw_body).unwrap_or_else(|_| json!({}))
    };
    let body_obj = if body.is_object() {
        body.clone()
    } else {
        json!({})
    };
    let action_raw = body_obj
        .get("action")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| {
            if query_action.is_empty() {
                None
            } else {
                Some(query_action.clone())
            }
        })
        .unwrap_or_else(|| {
            if method == Method::GET {
                "get_positions".to_string()
            } else {
                "open".to_string()
            }
        });
    let action = action_raw.to_ascii_lowercase();

    if action == "logout" {
        return crate::handlers::logout::logout(State(state.clone()), headers.clone()).await;
    }
    if action == "candles" {
        return crate::handlers::agent_candles::agent_candles(
            State(state.clone()),
            headers.clone(),
            uri.clone(),
        )
        .await;
    }

    let is_read_action = matches!(
        action.as_str(),
        "get_positions"
            | "positions"
            | "get_accounts"
            | "accounts"
            | "check_auth"
            | "auth_status"
            | "account_summary"
            | "get_trader"
            | "get_portfolios"
            | "portfolios"
    ) || method == Method::GET;

    let header_map = header_pairs(headers);
    let raw_key = extract_raw_api_key(&header_map);
    let is_jfx = crate::apikeys::is_valid_pat_format(raw_key.trim());

    let auth = match authenticate(state, headers, &raw_key, is_jfx, is_read_action, &action).await {
        Ok(outcome) => outcome,
        Err(resp) => return resp,
    };

    let mut ctx = TradeCtx {
        account_id: None,
        is_demo: true,
        authenticated_user_id: auth.user_id.clone(),
        key_id: auth.key_id.clone(),
        api_key_scopes: auth.scopes.clone(),
        is_browser_session: auth.is_browser,
        client_id: config.ctrader_client_id.clone(),
        client_secret: config.ctrader_client_secret.clone(),
        start_ms: now_ms(),
        method: method.as_str().to_string(),
        user_agent: headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        idempotency_key_header: headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .trim()
            .to_string(),
        access_token: auth.access_token.clone(),
    };
    let mut remint = RemintState {
        token: auth.access_token.clone(),
        reminted: false,
        remint_ok: false,
        remint_error: None,
        user_id: auth.user_id.clone(),
    };

    let default_account = auth.default_account_id;
    let requested = first_present_number(&body_obj, &query, "ctidTraderAccountId")
        .filter(|n| *n != 0.0)
        .or(default_account.map(|v| v as f64));
    let is_demo_query = query_get(&query, "isDemo").map(|s| json!(s));
    let is_demo_value = body_obj.get("isDemo").or(is_demo_query.as_ref());
    ctx.is_demo = parse_is_demo(is_demo_value, auth.default_is_demo);
    ctx.account_id = requested.map(|n| n as i64);

    // --- account probe (demo/live aware, self-healing) ---
    let mut accounts: Vec<Value> = Vec::new();
    let mut probe_error: Option<String> = None;
    match probe_accounts(state, &ctx, &mut remint).await {
        Ok(list) => {
            accounts = list;
            if accounts.is_empty() && ctx.account_id.is_none() {
                ctx.audit_log(state, 400).await;
                return api_error_response(
                    400,
                    api_key_error(
                        "no_ctrader_accounts",
                        Some("No cTrader accounts found for this user token."),
                        None,
                    ),
                );
            }
            if ctx.account_id.is_none() {
                let (chosen, _, _) = choose_ctrader_account(&accounts, ctx.is_demo, None);
                ctx.account_id = if chosen != 0 { Some(chosen) } else { None };
            } else if let Some(wanted) = ctx.account_id {
                let target = accounts
                    .iter()
                    .find(|a| js_number(a.get("ctidTraderAccountId")) == wanted as f64);
                let mismatch = target.is_some_and(|t| {
                    t.get("isLive")
                        .and_then(Value::as_bool)
                        .is_some_and(|live| if ctx.is_demo { live } else { !live })
                });
                if mismatch {
                    if let Some(alt) =
                        find_alt_account_for_host(&accounts, ctx.is_demo, Some(wanted as f64))
                    {
                        ctx.account_id = Some(js_number(alt.get("ctidTraderAccountId")) as i64);
                    }
                }
            }
        }
        Err(err) => probe_error = Some(err),
    }
    let accounts_seen = accounts.clone();
    let probe_error_seen = probe_error.clone();

    // REST fallback for account listing.
    if accounts.is_empty() && (action == "get_accounts" || action == "accounts") {
        match state.broker.accounts_via_rest(&remint.token).await {
            Ok(list) => {
                accounts = list;
                if ctx.account_id.is_none() && !accounts.is_empty() {
                    // REST shape uses ctidTraderAccountId already (mapped).
                    let (chosen, _, _) = choose_ctrader_account(&accounts, ctx.is_demo, None);
                    ctx.account_id = if chosen != 0 { Some(chosen) } else { None };
                }
            }
            Err(err) => {
                probe_error = Some(match &probe_error {
                    Some(prev) => format!("{prev}; rest {err}"),
                    None => format!("rest {err}"),
                });
            }
        }
        if accounts.is_empty() {
            eprintln!("[ctrader] get_accounts empty {:?}", probe_error);
            ctx.audit_log(state, 502).await;
            let detail = probe_error
                .as_ref()
                .map_or_else(String::new, |e| format!(" ({e})"));
            return json_response(
                502,
                json!({
                    "error": format!("cTrader returned no accounts{detail}"),
                    "accounts": [],
                }),
            );
        }
    }

    // Live requests need an actually-live account connected.
    if !ctx.is_demo {
        let has_live = accounts.iter().any(|a| {
            js_number(a.get("ctidTraderAccountId")).is_finite()
                && a.get("isLive").and_then(Value::as_bool) == Some(true)
        });
        if !has_live {
            ctx.audit_log(state, 400).await;
            return api_error_response(
                400,
                api_key_error(
                    "no_live_account_connected",
                    Some("isDemo:false but no live account is connected to this Broker Profile. Connect a live account on the Connect & Import page, or retry with isDemo:true."),
                    None,
                ),
            );
        }
    }

    if action == "get_portfolios" || action == "portfolios" {
        return actions::get_portfolios(state, &ctx).await;
    }
    if action == "get_accounts" || action == "accounts" {
        ctx.audit_log(state, 200).await;
        return json_response(
            200,
            json!({
                "ok": true,
                "defaultAccountId": ctx.account_id,
                "isDemo": ctx.is_demo,
                "accounts": accounts.iter().map(|a| json!({
                    "accountId": int_or_float(js_number(a.get("ctidTraderAccountId"))),
                    "traderLogin": a.get("traderLogin").map(|v| int_or_float(js_number(Some(v)))),
                    "broker": a.get("brokerTitleShort").and_then(Value::as_str)
                        .or_else(|| a.get("brokerName").and_then(Value::as_str))
                        .or_else(|| a.get("server").and_then(Value::as_str)),
                    "isLive": a.get("isLive").and_then(Value::as_bool) == Some(true),
                    "isDemo": a.get("isLive").and_then(Value::as_bool) != Some(true),
                })).collect::<Vec<_>>(),
            }),
        );
    }
    if action == "check_auth" || action == "auth_status" {
        ctx.audit_log(state, 200).await;
        return json_response(
            200,
            json!({
                "ok": true,
                "message": "cTrader credentials and API key authentication valid",
                "accountId": ctx.account_id,
                "isDemo": ctx.is_demo,
                "userId": ctx.authenticated_user_id,
            }),
        );
    }

    // --- main authenticated session ---
    let session = match open_main_session(state, &ctx, &mut remint).await {
        Ok(session) => session,
        Err(err) => {
            return outer_error(state, &ctx, &remint, &accounts_seen, &probe_error_seen, err).await;
        }
    };

    let result = actions::dispatch(state, &ctx, &session, &action, &body_obj, is_read_action).await;
    session.close();
    match result {
        Ok(resp) => resp,
        Err(err) => outer_error(state, &ctx, &remint, &accounts_seen, &probe_error_seen, err).await,
    }
}

fn first_present_number(body: &Value, query: &[(String, String)], key: &str) -> Option<f64> {
    if let Some(value) = body.get(key).filter(|v| !v.is_null()) {
        return Some(js_number(Some(value)));
    }
    query_get(query, key).map(|s| s.parse::<f64>().unwrap_or(f64::NAN))
}
