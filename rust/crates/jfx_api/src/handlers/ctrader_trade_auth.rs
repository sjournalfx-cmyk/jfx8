//! Trade auth strategy (`trade.ts` authentication block, split out).
//!
//! 1. Verified JFX web session → DB-stored cTrader grant
//! 2. JFX PAT (`jfx_pat_…`) → scope + RPC rate-limit → DB grant
//! 3. Raw cTrader access token (backward compat for external tools)

use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Map};

use crate::apikeys::{check_scopes, hash_api_key};
use crate::auth::require_user;
use crate::ctrader::api_key_error;
use crate::ctrader_token::load_user_ctrader_access_token;
use crate::handlers::ctrader_trade::{api_error_response, now_ms};
use crate::handlers::json_response;
use crate::state::AppState;

pub(crate) struct AuthOutcome {
    pub(crate) access_token: String,
    pub(crate) user_id: Option<String>,
    pub(crate) key_id: Option<String>,
    pub(crate) scopes: Option<Vec<String>>,
    pub(crate) default_account_id: Option<i64>,
    pub(crate) default_is_demo: bool,
    pub(crate) is_browser: bool,
}

pub(crate) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    raw_key: &str,
    is_jfx: bool,
    is_read_action: bool,
    action: &str,
) -> Result<AuthOutcome, Response> {
    let config = &state.config;
    let browser_auth = if is_jfx {
        None
    } else {
        Some(require_user(&*state.upstream, config, headers).await)
    };

    if let Some(auth) = &browser_auth {
        if auth.ok && auth.user_id.is_some() {
            if !config.service_configured() {
                return Err(json_response(
                    503,
                    json!({ "error": "Database service not configured on server" }),
                ));
            }
            let user_id = auth.user_id.clone().unwrap_or_default();
            let connected = load_account(state, &user_id).await?;
            let Some(connected) = connected else {
                return Err(json_response(
                    400,
                    json!({
                        "error": "ctrader_not_connected",
                        "message": "Connect cTrader before requesting account data.",
                    }),
                ));
            };
            return Ok(AuthOutcome {
                access_token: connected.access_token,
                user_id: Some(user_id),
                key_id: None,
                scopes: None,
                default_account_id: connected.default_account_id,
                default_is_demo: connected.default_is_demo,
                is_browser: true,
            });
        }
    }

    if is_jfx {
        if !config.service_configured() {
            return Err(api_error_response(
                503,
                api_key_error(
                    "service_unavailable",
                    Some("Database service not configured on server"),
                    None,
                ),
            ));
        }
        let key_hash = hash_api_key(raw_key.trim());
        let row = state
            .upstream
            .fetch_api_key_row(&key_hash)
            .await
            .ok()
            .flatten();
        let Some(row) = row else {
            return Err(api_error_response(
                401,
                api_key_error(
                    "invalid_api_key",
                    Some("API key not recognised. Copy the full key from Settings → Developer Tools (it starts with jfx_pat_) and send it as X-API-Key or Authorization: Bearer."),
                    None,
                ),
            ));
        };
        if let Some(expires) = &row.expires_at {
            if crate::trading_locks::parse_ts_ms(expires).is_some_and(|t| t <= now_ms()) {
                return Err(api_error_response(
                    401,
                    api_key_error(
                        "expired_api_key",
                        Some("This API key has expired. Create a new one in Settings → Developer Tools."),
                        None,
                    ),
                ));
            }
        }
        let scopes = row.scopes.clone();
        let required_scope = if !is_read_action {
            "trades:write"
        } else if action == "account_summary" || action == "get_trader" {
            "account:read"
        } else {
            "trades:read"
        };
        let scope_error = |need: &str, msg: String, hint: String| {
            let mut extra = Map::new();
            extra.insert("need".to_string(), json!(need));
            extra.insert("have".to_string(), json!(scopes.clone()));
            extra.insert("hint".to_string(), json!(hint));
            api_error_response(
                403,
                api_key_error("insufficient_scope", Some(&msg), Some(extra)),
            )
        };
        if required_scope == "account:read" {
            if !check_scopes(&scopes, "account:read") {
                return Err(scope_error(
                    "account:read",
                    "This key lacks account:read. Recreate it in Settings → Developer Tools with account:read enabled.".to_string(),
                    "Recreate the key in Settings → Developer Tools with account:read enabled".to_string(),
                ));
            }
        } else {
            let has = crate::jfxkey::has_trade_scope(&scopes, required_scope);
            if !has {
                let (msg, hint) = if required_scope == "trades:write" {
                    (
                        "This key lacks trades:write. Recreate it in Settings → Developer Tools with trades:write enabled.".to_string(),
                        "Recreate the key in Settings → Developer Tools with trades:write enabled".to_string(),
                    )
                } else {
                    (
                        "This key lacks trades:read (or trades:write).".to_string(),
                        "Requires trades:read (or trades:write)".to_string(),
                    )
                };
                return Err(scope_error(required_scope, msg, hint));
            }
        }

        match state
            .upstream
            .rpc_consume_api_key_rate_limit(&row.user_id, &row.id)
            .await
        {
            Err(()) => {
                return Err(api_error_response(
                    503,
                    api_key_error(
                        "rate_limiter_unavailable",
                        Some("Rate-limiter check failed on the server. Try again shortly."),
                        None,
                    ),
                ));
            }
            Ok(false) => {
                let mut extra = Map::new();
                extra.insert("retry_after".to_string(), json!(60));
                let mut resp = api_error_response(
                    429,
                    api_key_error(
                        "rate_limited",
                        Some("Too many requests for this key. Wait 60s and retry."),
                        Some(extra),
                    ),
                );
                resp.headers_mut()
                    .insert("Retry-After", "60".parse().expect("static header value"));
                return Err(resp);
            }
            Ok(true) => {}
        }
        state.upstream.touch_api_key(&row.id).await;

        let connected = load_account(state, &row.user_id).await?;
        let Some(connected) = connected else {
            return Err(json_response(
                400,
                json!({
                    "error": "ctrader_not_connected",
                    "message": "Your JFX API key is valid, but your cTrader account has not been connected yet. Please connect cTrader once on the Connect & Import page in the web app.",
                }),
            ));
        };
        return Ok(AuthOutcome {
            access_token: connected.access_token,
            user_id: Some(row.user_id.clone()),
            key_id: Some(row.id.clone()),
            scopes: Some(scopes),
            default_account_id: connected.default_account_id,
            default_is_demo: connected.default_is_demo,
            is_browser: false,
        });
    }

    if !raw_key.trim().is_empty() {
        // Direct cTrader access token (backward compat for external tools).
        return Ok(AuthOutcome {
            access_token: raw_key.trim().to_string(),
            user_id: None,
            key_id: None,
            scopes: None,
            default_account_id: None,
            default_is_demo: true,
            is_browser: false,
        });
    }

    Err(api_error_response(
        401,
        api_key_error(
            "missing_api_key",
            Some("Missing X-API-Key or Authorization header. Send X-API-Key: jfx_pat_... or Authorization: Bearer jfx_pat_..."),
            None,
        ),
    ))
}

async fn load_account(
    state: &AppState,
    user_id: &str,
) -> Result<Option<crate::ctrader_token::ConnectedAccess>, Response> {
    match load_user_ctrader_access_token(
        &*state.upstream,
        &*state.broker,
        &state.config.ctrader_client_id,
        &state.config.ctrader_client_secret,
        user_id,
        false,
        now_ms(),
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(err) => {
            eprintln!("[trade] auth error {err}");
            if err == "ctrader_refresh_in_progress" {
                let mut extra = Map::new();
                let _ = &mut extra;
                let mut resp = api_error_response(
                    503,
                    api_key_error(
                        "ctrader_refresh_in_progress",
                        Some("cTrader is refreshing this account. Retry in a moment."),
                        None,
                    ),
                );
                resp.headers_mut()
                    .insert("Retry-After", "1".parse().expect("static header value"));
                Err(resp)
            } else {
                Err(api_error_response(
                    500,
                    api_key_error("auth_failed", Some(&err), None),
                ))
            }
        }
    }
}
