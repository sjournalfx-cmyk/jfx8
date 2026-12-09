//! `GET /api/ctrader/accounts` (`api/ctrader/accounts.ts`).
//!
//! Lists the trading accounts an access token was granted: probe both WS
//! hosts (2149), fall back to the Spotware Connect REST list, dedupe by
//! account id. TS checks no method (any method lists accounts) — preserved.

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::auth::bearer_token;
use crate::ctrader::{js_number, map_ws_account};
use crate::ctrader_broker::SessionOpen;
use crate::handlers::{apply_cors, json_response};
use crate::state::AppState;

/// Accounts handler entrypoint (any method except OPTIONS → 204, TS parity).
pub async fn accounts(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let mut resp = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        accounts_inner(&state, &headers).await
    };
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().expect("static header"),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header"),
    );
    apply_cors(&headers, &mut resp);
    resp
}

async fn fetch_from_host(
    state: &AppState,
    is_demo: bool,
    access_token: &str,
    errors: &mut Vec<String>,
) -> Vec<Value> {
    let host = if is_demo {
        "demo.ctraderapi.com"
    } else {
        "live.ctraderapi.com"
    };
    let session = match state
        .broker
        .open_session(&SessionOpen {
            is_demo,
            account_id: None,
            access_token: access_token.to_string(),
            client_id: state.config.ctrader_client_id.clone(),
            client_secret: state.config.ctrader_client_secret.clone(),
        })
        .await
    {
        Ok(session) => session,
        Err(err) => {
            errors.push(format!("{host}: {err}"));
            return Vec::new();
        }
    };
    let result = session
        .send(
            crate::ctrader::pt::GET_ACCOUNTS_BY_TOKEN_REQ,
            json!({ "accessToken": access_token }),
        )
        .await;
    session.close();
    match result {
        Ok(account_list) => {
            let raw = account_list
                .get("ctidTraderAccount")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            raw.iter().map(map_ws_account).collect()
        }
        Err(err) => {
            errors.push(format!("{host}: {err}"));
            Vec::new()
        }
    }
}

async fn accounts_inner(state: &AppState, headers: &HeaderMap) -> Response {
    let access_token = bearer_token(headers);
    if access_token.is_empty() {
        return json_response(401, json!({ "error": "Missing Authorization header" }));
    }
    let client_id = &state.config.ctrader_client_id;
    let client_secret = &state.config.ctrader_client_secret;
    if client_id.is_empty() || client_secret.is_empty() {
        let mut missing = Vec::new();
        if client_id.is_empty() {
            missing.push("CTRADER_CLIENT_ID");
        }
        if client_secret.is_empty() {
            missing.push("CTRADER_CLIENT_SECRET");
        }
        return json_response(
            503,
            json!({
                "error": "cTrader OAuth credentials are not configured for this deployment",
                "missing": missing,
            }),
        );
    }

    let mut errors: Vec<String> = Vec::new();
    let mut merged = fetch_from_host(state, true, &access_token, &mut errors).await;
    merged.extend(fetch_from_host(state, false, &access_token, &mut errors).await);

    if merged.is_empty() {
        match state.broker.accounts_via_rest(&access_token).await {
            Ok(list) => merged = list,
            Err(err) => {
                if err.starts_with("rest:") {
                    errors.push(err);
                } else {
                    errors.push(format!("rest: {err}"));
                }
            }
        }
    }

    let mut seen: Vec<Value> = Vec::new();
    let mut seen_ids: Vec<f64> = Vec::new();
    for account in merged {
        let id = js_number(account.get("ctidTraderAccountId"));
        if !seen_ids.contains(&id) {
            seen_ids.push(id);
            seen.push(account);
        }
    }

    if seen.is_empty() && !errors.is_empty() {
        eprintln!("cTrader accounts: none returned {}", errors.join("; "));
        return json_response(
            502,
            json!({
                "error": format!("cTrader returned no accounts ({})", errors.join("; ")),
                "accounts": [],
            }),
        );
    }
    json_response(200, json!({ "accounts": seen }))
}
