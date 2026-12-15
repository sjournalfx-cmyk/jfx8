//! `GET /api/ctrader/candles` — agent live candles (`api/_lib/candlesHandler.ts`).
//!
//! HTTP/auth/validation/audit are ported. The broker WebSocket session
//! (`ctraderSession`) lives behind [`crate::upstream::Upstream::ctrader_candles`]
//! (production: [`crate::ctrader_live`], same session code as the harvester);
//! [`crate::upstream::Upstream::ctrader_symbols`] supplies symbol resolution.
//! The original empty-bars retry dereferenced a closed session
//! (`session = null` then `session.send`) — the Rust port keeps one bounded
//! retry through the trait instead (see report).

use std::collections::BTreeMap;

use axum::extract::State;
use axum::http::Uri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::apikeys::{
    extract_raw_key, failure_body, is_valid_pat_format, resolve_symbol_id, suggest_symbols,
    verify_api_key, BrokerSymbol,
};
use crate::auth::require_user;
use crate::handlers::timeframes::{resolve_timeframe, to_timestamp_ms};
use crate::handlers::{error_response, header_pairs, parse_query, query_get};
use crate::jfxkey::parse_is_demo;
use crate::state::AppState;
use crate::upstream::CtraderCandlesRequest;

/// Agent live-candles endpoint (session or PAT `trades:read`).
pub async fn agent_candles(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let raw_query = uri.query().unwrap_or_default().to_string();
    let start_ms = chrono::Utc::now().timestamp_millis();
    let query = parse_query(&raw_query);
    let raw_key = extract_raw_key(&header_pairs(&headers));
    let mut key_id: Option<String> = None;
    let authenticated_user_id: Option<String>;
    let access_token: String;
    let default_account_id: i64;
    let default_is_demo: bool;

    // TS checks cTrader credentials before auth; keep that order so a
    // misconfigured deployment fails identically.
    if state.config.ctrader_client_id.is_empty() || state.config.ctrader_client_secret.is_empty() {
        return with_headers(error_response(
            503,
            "cTrader credentials not configured on server",
        ));
    }

    let is_pat = is_valid_pat_format(&raw_key);
    if !is_pat {
        let session_auth = require_user(&*state.upstream, &state.config, &headers).await;
        if session_auth.ok {
            let user_id = session_auth.user_id.unwrap_or_default();
            match state.upstream.load_ctrader_connection(&user_id).await {
                Ok(Some(connected)) => {
                    access_token = connected.access_token;
                    default_account_id = connected.default_account_id;
                    default_is_demo = connected.default_is_demo;
                    authenticated_user_id = Some(user_id);
                }
                Ok(None) => {
                    return with_headers(error_response(400, "ctrader_not_connected"));
                }
                Err(message) => {
                    return with_headers(error_response(400, &message));
                }
            }
        } else {
            return with_headers(error_response(
                401,
                "Missing X-API-Key or Authorization header",
            ));
        }
    } else {
        let verified = verify_api_key(
            &*state.upstream,
            state.config.service_configured(),
            &raw_key,
            "trades:read",
            true,
        )
        .await;
        if let Some((status, body)) = failure_body(&verified) {
            let mut resp = (
                StatusCode::from_u16(status).unwrap_or(StatusCode::UNAUTHORIZED),
                Json(body),
            )
                .into_response();
            if status == 429 {
                resp.headers_mut()
                    .insert("Retry-After", "60".parse().unwrap());
            }
            return with_headers(resp);
        }
        let crate::apikeys::ApiKeyVerifyResult::Ok(identity) = verified else {
            return with_headers(error_response(401, "invalid_api_key"));
        };
        authenticated_user_id = Some(identity.user_id.clone());
        key_id = Some(identity.key_id.clone());
        match state
            .upstream
            .load_ctrader_connection(&identity.user_id)
            .await
        {
            Ok(Some(connected)) => {
                access_token = connected.access_token;
                default_account_id = connected.default_account_id;
                default_is_demo = connected.default_is_demo;
            }
            Ok(None) => {
                return with_headers(error_response(400, "ctrader_not_connected"));
            }
            Err(message) => {
                return with_headers(error_response(400, &message));
            }
        }
    }

    let raw_symbol = ["symbol", "pair", "instrument", "ticker"]
        .iter()
        .find_map(|name| query_get(&query, name))
        .unwrap_or_default()
        .to_string();
    let raw_symbol_id: i64 = query_get(&query, "symbolId")
        .or_else(|| query_get(&query, "symbol_id"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if raw_symbol.is_empty() && raw_symbol_id == 0 {
        audit(
            &state,
            key_id.as_deref(),
            authenticated_user_id.as_deref(),
            400,
            start_ms,
            &headers,
        )
        .await;
        return with_headers(error_response(
            400,
            "Query param 'symbol' (e.g. ?symbol=EURUSD) or 'symbolId' (e.g. ?symbolId=4) is required, plus ?timeframe=H1",
        ));
    }
    let timeframe_raw = query_get(&query, "timeframe").unwrap_or("H1");
    let Some((timeframe, period)) = resolve_timeframe(timeframe_raw) else {
        audit(
            &state,
            key_id.as_deref(),
            authenticated_user_id.as_deref(),
            400,
            start_ms,
            &headers,
        )
        .await;
        return with_headers(error_response(
            400,
            &format!("Unknown timeframe '{timeframe_raw}'."),
        ));
    };
    let count: i64 = query_get(&query, "count")
        .or_else(|| query_get(&query, "limit"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|n| n as i64)
        .unwrap_or(500)
        .clamp(1, 5000);
    let from_ms = to_timestamp_ms(query_get(&query, "from"));
    let to_ms = to_timestamp_ms(query_get(&query, "to"));
    let mut account_id: i64 = query_get(&query, "ctidTraderAccountId")
        .or_else(|| query_get(&query, "accountId"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default_account_id);
    let is_demo = parse_is_demo(
        &query_get(&query, "isDemo")
            .map(Value::from)
            .unwrap_or(Value::Null),
        default_is_demo,
    );

    // Resolve the account + symbol through the broker session.
    let symbols_raw = match state
        .upstream
        .ctrader_symbols(account_id, is_demo, &access_token)
        .await
    {
        Ok(symbols) => symbols,
        Err(message) => {
            audit(
                &state,
                key_id.as_deref(),
                authenticated_user_id.as_deref(),
                500,
                start_ms,
                &headers,
            )
            .await;
            return with_headers(error_response(500, &message));
        }
    };
    let symbols: Vec<BrokerSymbol> = symbols_raw.iter().map(BrokerSymbol::from_json).collect();
    if account_id == 0 {
        // TS asks the broker for accounts by token when no account is known;
        // the seam returns symbols for the default account, so mirror the
        // "no accounts" failure only when the seam reports none.
        if symbols.is_empty() {
            audit(
                &state,
                key_id.as_deref(),
                authenticated_user_id.as_deref(),
                400,
                start_ms,
                &headers,
            )
            .await;
            return with_headers(error_response(
                400,
                "No cTrader accounts found for this user",
            ));
        }
        account_id = symbols.first().map(|s| s.symbol_id).unwrap_or(0);
    }

    let resolved = if !raw_symbol.is_empty() {
        match resolve_symbol_id(&symbols, &raw_symbol) {
            Some(resolved) => resolved,
            None => {
                let suggestions = suggest_symbols(&symbols, &raw_symbol, 5);
                audit(
                    &state,
                    key_id.as_deref(),
                    authenticated_user_id.as_deref(),
                    400,
                    start_ms,
                    &headers,
                )
                .await;
                let mut body = json!({ "error": format!("Symbol '{raw_symbol}' not found on account {account_id}") });
                if !suggestions.is_empty() {
                    body["suggestions"] = json!(suggestions);
                }
                return with_headers((StatusCode::BAD_REQUEST, Json(body)).into_response());
            }
        }
    } else {
        match symbols.iter().find(|s| s.symbol_id == raw_symbol_id) {
            Some(by_id) => crate::apikeys::ResolvedSymbol {
                symbol_id: raw_symbol_id,
                symbol_name: if by_id.symbol_name.is_empty() {
                    raw_symbol_id.to_string()
                } else {
                    by_id.symbol_name.clone()
                },
                digits: by_id
                    .digits
                    .unwrap_or(if by_id.symbol_name.contains("JPY") {
                        3
                    } else {
                        5
                    }),
            },
            None => {
                audit(
                    &state,
                    key_id.as_deref(),
                    authenticated_user_id.as_deref(),
                    400,
                    start_ms,
                    &headers,
                )
                .await;
                return with_headers(error_response(
                    400,
                    &format!("symbolId {raw_symbol_id} not found on account {account_id}"),
                ));
            }
        }
    };

    let request = CtraderCandlesRequest {
        access_token,
        account_id,
        symbol_id: resolved.symbol_id,
        symbol_name: resolved.symbol_name.clone(),
        digits: resolved.digits,
        timeframe: timeframe.clone(),
        period,
        count,
        from_ms,
        to_ms,
        is_demo,
    };

    let mut bars = match state.upstream.ctrader_candles(&request).await {
        Ok(bars) => bars,
        Err(message) => {
            audit(
                &state,
                key_id.as_deref(),
                authenticated_user_id.as_deref(),
                500,
                start_ms,
                &headers,
            )
            .await;
            return with_headers(error_response(500, &message));
        }
    };
    let mut retried_empty = false;
    if bars.is_empty() && from_ms.is_none() && to_ms.is_none() {
        // One bounded retry (see module docs: TS retried on a closed session).
        if let Ok(retry) = state.upstream.ctrader_candles(&request).await {
            bars = retry;
            retried_empty = true;
        }
    }
    bars.sort_by_key(|b| b.time);

    let mut by_time: BTreeMap<i64, crate::harvest::Bar> = BTreeMap::new();
    for bar in &bars {
        by_time.insert(bar.time, bar.clone());
    }
    let bars: Vec<crate::harvest::Bar> = by_time.into_values().collect();

    let mut warnings: Vec<String> = Vec::new();
    if bars.is_empty() {
        warnings.push("no_bars_for_window".to_string());
    } else if retried_empty {
        warnings.push("first_fetch_returned_no_bars_retried_ok".to_string());
    }

    audit(
        &state,
        key_id.as_deref(),
        authenticated_user_id.as_deref(),
        200,
        start_ms,
        &headers,
    )
    .await;
    let mut body = json!({
        "ok": true,
        "symbol": resolved.symbol_name,
        "symbolId": resolved.symbol_id,
        "timeframe": timeframe,
        "digits": resolved.digits,
        "unit": "price",
        "accountId": account_id,
        "isDemo": is_demo,
        "count": bars.len(),
        "bars": bars,
    });
    if !warnings.is_empty() {
        body["warnings"] = json!(warnings);
    }
    with_headers((StatusCode::OK, Json(body)).into_response())
}

use crate::handlers::agent_helpers::{audit, with_headers};
