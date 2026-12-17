//! `POST /api/ctrader/refresh` (`api/ctrader/refresh.ts`).
//!
//! Serves the cached access token while valid (refresh tokens are
//! single-use); otherwise mints under the 30s DB lease from the cookie
//! grant or — for the cookie-less native APK — the DB-stored grant, then
//! persists the rotated pair and resets the cookie.

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::auth::require_user;
use crate::ctrader::{cookie_value, encode_uri_component, iso_from_ms, js_number};
use crate::handlers::{apply_cors, header_pairs, json_response};
use crate::state::AppState;
use crate::trading_locks::parse_ts_ms;
use crate::upstream::PersistTokenArgs;

const REFRESH_COOKIE: &str = "jfx_ctrader_refresh";

/// Refresh handler entrypoint (any method; TS: OPTIONS → POST-only).
pub async fn refresh(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let mut resp = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if method != Method::POST {
        json_response(405, json!({ "error": "Method not allowed" }))
    } else {
        refresh_inner(&state, &headers).await
    };
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "POST, OPTIONS".parse().expect("static header"),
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

async fn refresh_inner(state: &AppState, headers: &HeaderMap) -> Response {
    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        let error = auth.error.unwrap_or_else(|| "Unauthorized".to_string());
        return json_response(auth.status, json!({ "error": error }));
    }
    let Some(user_id) = auth.user_id else {
        return json_response(401, json!({ "error": "Invalid or expired session" }));
    };

    if state.config.supabase_url.is_empty() || state.config.supabase_service_role_key.is_empty() {
        return json_response(
            503,
            json!({ "error": "Database service is required to refresh cTrader securely" }),
        );
    }

    let now_ms = chrono::Utc::now().timestamp_millis();

    // Serve the cached access token while valid (60s skew, TS semantics).
    if let Ok(Some(row)) = state.upstream.ctrader_token_row(&user_id).await {
        let access = row
            .get("access_token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let expires_at = row
            .get("access_token_expires_at")
            .and_then(Value::as_str)
            .and_then(parse_ts_ms);
        if !access.is_empty() {
            if let Some(expires) = expires_at {
                if expires > now_ms + 60_000 {
                    return json_response(
                        200,
                        json!({
                            "ok": true,
                            "access_token": access,
                            "expires_in": (expires - now_ms).div_euclid(1000),
                        }),
                    );
                }
            }
        }
    }

    // Cookie grant first; native fallback is the DB-stored grant.
    let mut refresh_token = cookie_value(&header_pairs(headers), REFRESH_COOKIE);
    if refresh_token.is_empty() {
        if let Ok(Some(row)) = state.upstream.ctrader_token_row(&user_id).await {
            refresh_token = row
                .get("refresh_token")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
        if refresh_token.is_empty() {
            return json_response(401, json!({ "error": "Missing cTrader session" }));
        }
    }

    let client_id = state.config.oauth_client_id().to_string();
    let client_secret = state.config.ctrader_client_secret.clone();
    if client_id.is_empty() || client_secret.is_empty() {
        return json_response(
            503,
            json!({ "error": "cTrader OAuth credentials are not configured for this deployment" }),
        );
    }

    let lease_acquired = match state.upstream.set_refresh_lease(&user_id, true).await {
        Ok(granted) => granted,
        Err(err) => return json_response(500, json!({ "error": err })),
    };
    if !lease_acquired {
        let mut resp = json_response(503, json!({ "error": "ctrader_refresh_in_progress" }));
        resp.headers_mut()
            .insert("Retry-After", "1".parse().expect("static header value"));
        return resp;
    }

    // Everything below releases the lease (TS `finally`).
    let result = refresh_mint(
        state,
        &user_id,
        &refresh_token,
        &client_id,
        &client_secret,
        now_ms,
    )
    .await;
    let _ = state.upstream.set_refresh_lease(&user_id, false).await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn refresh_mint(
    state: &AppState,
    user_id: &str,
    refresh_token: &str,
    client_id: &str,
    client_secret: &str,
    now_ms: i64,
) -> Response {
    let token_resp = match state
        .broker
        .refresh_grant(refresh_token, client_id, client_secret)
        .await
    {
        Ok(resp) => resp,
        Err(err) => return json_response(500, json!({ "error": err })),
    };
    let tokens = &token_resp.body;
    if !(200..300).contains(&token_resp.status) {
        eprintln!("cTrader refresh failed: {}", token_resp.status);
        return json_response(
            502,
            json!({ "error": "Token refresh failed", "status": token_resp.status }),
        );
    }
    let has_error = ["errorCode", "error"]
        .iter()
        .any(|k| tokens.get(*k).is_some_and(|v| !v.is_null()));
    if has_error {
        let message = ["description", "error_description", "errorCode", "error"]
            .iter()
            .find_map(|k| tokens.get(*k).and_then(Value::as_str))
            .unwrap_or("Token refresh failed")
            .to_string();
        eprintln!(
            "cTrader refresh errorCode: {}",
            tokens
                .get("errorCode")
                .map_or("", |v| v.as_str().unwrap_or(""))
        );
        return json_response(
            502,
            json!({
                "error": message,
                "errorCode": tokens.get("errorCode").cloned().unwrap_or(Value::Null),
            }),
        );
    }

    // cTrader uses camelCase; accept snake_case too (TS bug fix parity).
    let access_token = ["accessToken", "access_token"]
        .iter()
        .find_map(|k| tokens.get(*k).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    if access_token.is_empty() {
        return json_response(
            502,
            json!({ "error": "cTrader refresh returned no access token" }),
        );
    }
    let new_refresh_token = ["refreshToken", "refresh_token"]
        .iter()
        .find_map(|k| tokens.get(*k).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    if new_refresh_token.is_empty() {
        return json_response(
            502,
            json!({ "error": "cTrader refresh returned no replacement refresh token" }),
        );
    }

    let expires_raw = js_number(tokens.get("expiresIn").or_else(|| tokens.get("expires_in")));
    let expires_seconds = if expires_raw.is_finite() {
        (expires_raw as i64).max(60)
    } else {
        300
    };
    if let Err(err) = state
        .upstream
        .persist_rotated_token(&PersistTokenArgs {
            user_id: user_id.to_string(),
            new_refresh_token: new_refresh_token.clone(),
            previous_token: Some(refresh_token.to_string()),
            new_access_token: Some(access_token),
            access_token_expires_at: Some(iso_from_ms(now_ms + expires_seconds * 1000)),
        })
        .await
    {
        eprintln!("[cTrader] Refresh: failed to persist token {err}");
        return json_response(
            503,
            json!({ "error": "Could not securely rotate the cTrader connection. Please reconnect." }),
        );
    }

    let mut resp = Json(json!({ "ok": true })).into_response();
    resp.headers_mut().insert(
        "Set-Cookie",
        format!(
            "{REFRESH_COOKIE}={}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=31536000",
            encode_uri_component(&new_refresh_token)
        )
        .parse()
        .expect("static cookie value"),
    );
    resp
}
