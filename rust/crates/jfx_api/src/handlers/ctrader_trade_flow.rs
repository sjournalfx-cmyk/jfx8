//! Trade session flow: token re-mint self-heal, account probe, main
//! session open, and the outer error mapping (split from `ctrader_trade`).

use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::ctrader::{api_key_error, is_invalid_token_error, js_number};
use crate::ctrader_broker::SessionOpen;
use crate::ctrader_token::load_user_ctrader_access_token;
use crate::handlers::ctrader_trade::{api_error_response, now_ms, TradeCtx};
use crate::handlers::json_response;
use crate::state::AppState;

pub(crate) async fn outer_error(
    state: &AppState,
    ctx: &TradeCtx,
    remint: &RemintState,
    accounts_seen: &[Value],
    probe_error_seen: &Option<String>,
    message: String,
) -> Response {
    let lower = message.to_ascii_lowercase();
    if lower.contains("route request") || lower.contains("no account") {
        ctx.audit_log(state, 400).await;
        let host_name = if ctx.is_demo { "demo" } else { "live" };
        return api_error_response(
            400,
            api_key_error(
                "no_account_on_host",
                Some(&format!(
                    "cTrader rejected the account for this request: {message}. The requested account may live on the {host_name} host only — retry without an explicit accountId, or reconnect the account on the Connect & Import page."
                )),
                None,
            ),
        );
    }
    if is_invalid_token_error(&message) {
        ctx.audit_log(state, 401).await;
        let token_ids: Vec<i64> = accounts_seen
            .iter()
            .map(|a| js_number(a.get("ctidTraderAccountId")) as i64)
            .collect();
        let not_granted = ctx
            .account_id
            .is_some_and(|id| !token_ids.is_empty() && !token_ids.contains(&id));
        let detail = if not_granted {
            format!(
                "This cTrader account ({}) isn't authorised by your current cTrader connection. Reconnect cTrader and tick this account.",
                ctx.account_id.unwrap_or_default()
            )
        } else if remint.remint_ok {
            "cTrader rejected the access token even with a freshly issued token. Disconnect and reconnect cTrader.".to_string()
        } else if let Some(err) = &remint.remint_error {
            format!(
                "cTrader rejected the access token and the saved connection could not be renewed ({err}). Disconnect and reconnect cTrader."
            )
        } else {
            "cTrader rejected the access token. Disconnect and reconnect cTrader.".to_string()
        };
        return json_response(
            401,
            json!({
                "error": "ctrader_token_invalid",
                "message": detail,
                "diag": {
                    "accountId": ctx.account_id,
                    "isDemo": ctx.is_demo,
                    "reminted": remint.reminted,
                    "remintOk": remint.remint_ok,
                    "remintError": remint.remint_error,
                    "tokenAccounts": token_ids,
                    "probeError": probe_error_seen,
                },
            }),
        );
    }
    ctx.audit_log(state, 500).await;
    json_response(
        500,
        json!({ "error": if message.is_empty() { "Trading request failed".to_string() } else { message } }),
    )
}

pub(crate) struct RemintState {
    pub(crate) token: String,
    pub(crate) reminted: bool,
    pub(crate) remint_ok: bool,
    pub(crate) remint_error: Option<String>,
    pub(crate) user_id: Option<String>,
}

impl RemintState {
    async fn remint_user_token(&mut self, state: &AppState) -> bool {
        if self.reminted || self.user_id.is_none() || !state.config.service_configured() {
            return false;
        }
        self.reminted = true;
        let user_id = self.user_id.clone().unwrap_or_default();
        match load_user_ctrader_access_token(
            &*state.upstream,
            &*state.broker,
            &state.config.ctrader_client_id,
            &state.config.ctrader_client_secret,
            &user_id,
            true,
            now_ms(),
        )
        .await
        {
            Ok(Some(fresh)) => {
                self.token = fresh.access_token;
                self.remint_ok = true;
                true
            }
            Ok(None) => false,
            Err(err) => {
                if err == "ctrader_refresh_in_progress" {
                    for _ in 0..4 {
                        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                        if let Ok(Some(after)) = load_user_ctrader_access_token(
                            &*state.upstream,
                            &*state.broker,
                            &state.config.ctrader_client_id,
                            &state.config.ctrader_client_secret,
                            &user_id,
                            false,
                            now_ms(),
                        )
                        .await
                        {
                            if after.access_token != self.token {
                                self.token = after.access_token;
                                self.remint_ok = true;
                                return true;
                            }
                        }
                    }
                }
                eprintln!("[trade] token re-mint failed {err}");
                self.remint_error = Some(err);
                false
            }
        }
    }
}

pub(crate) async fn probe_accounts(
    state: &AppState,
    ctx: &TradeCtx,
    remint: &mut RemintState,
) -> Result<Vec<Value>, String> {
    let open = |token: &str| SessionOpen {
        is_demo: ctx.is_demo,
        account_id: None,
        access_token: token.to_string(),
        client_id: ctx.client_id.clone(),
        client_secret: ctx.client_secret.clone(),
    };
    let session = match state.broker.open_session(&open(&remint.token)).await {
        Ok(s) => s,
        Err(err) => {
            if is_invalid_token_error(&err) && remint.remint_user_token(state).await {
                state.broker.open_session(&open(&remint.token)).await?
            } else {
                return Err(err);
            }
        }
    };
    let list_result = session
        .send(
            crate::ctrader::pt::GET_ACCOUNTS_BY_TOKEN_REQ,
            json!({ "accessToken": remint.token }),
        )
        .await;
    let list = match list_result {
        Ok(payload) => payload,
        Err(err) => {
            if is_invalid_token_error(&err) && remint.remint_user_token(state).await {
                session
                    .send(
                        crate::ctrader::pt::GET_ACCOUNTS_BY_TOKEN_REQ,
                        json!({ "accessToken": remint.token }),
                    )
                    .await?
            } else {
                session.close();
                return Err(err);
            }
        }
    };
    session.close();
    Ok(list
        .get("ctidTraderAccount")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub(crate) async fn open_main_session(
    state: &AppState,
    ctx: &TradeCtx,
    remint: &mut RemintState,
) -> Result<crate::ctrader_broker::SharedSession, String> {
    let open = |token: &str| SessionOpen {
        is_demo: ctx.is_demo,
        account_id: ctx.account_id,
        access_token: token.to_string(),
        client_id: ctx.client_id.clone(),
        client_secret: ctx.client_secret.clone(),
    };
    match state.broker.open_session(&open(&remint.token)).await {
        Ok(s) => Ok(s),
        Err(err) => {
            if is_invalid_token_error(&err) && remint.remint_user_token(state).await {
                state.broker.open_session(&open(&remint.token)).await
            } else {
                Err(err)
            }
        }
    }
}

pub(crate) async fn diag_app(state: &AppState) -> Response {
    let raw_id = std::env::var("CTRADER_CLIENT_ID").unwrap_or_default();
    let raw_secret = std::env::var("CTRADER_CLIENT_SECRET").unwrap_or_default();
    let client_id = state.config.ctrader_client_id.clone();
    let client_secret = state.config.ctrader_client_secret.clone();
    let mut out = Map::new();
    out.insert(
        "clientIdPrefix".to_string(),
        json!(client_id.chars().take(6).collect::<String>()),
    );
    out.insert("clientIdLength".to_string(), json!(client_id.len()));
    out.insert(
        "rawIdHasWhitespace".to_string(),
        json!(raw_id != raw_id.trim()),
    );
    out.insert(
        "viteIdMatches".to_string(),
        json!(state.config.vite_ctrader_client_id == client_id),
    );
    out.insert("secretLength".to_string(), json!(client_secret.len()));
    out.insert(
        "rawSecretHasWhitespace".to_string(),
        json!(raw_secret != raw_secret.trim()),
    );
    for is_demo in [true, false] {
        let host = if is_demo {
            "demo.ctraderapi.com"
        } else {
            "live.ctraderapi.com"
        };
        let value = match state
            .broker
            .open_session(&SessionOpen {
                is_demo,
                account_id: None,
                access_token: String::new(),
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
            })
            .await
        {
            Ok(session) => {
                session.close();
                "app auth ok".to_string()
            }
            Err(err) => err,
        };
        out.insert(host.to_string(), json!(value));
    }
    json_response(200, Value::Object(out))
}

impl TradeCtx {
    /// Fire-and-forget audit row for PAT calls (TS `auditLog`).
    pub async fn audit_log(&self, state: &AppState, status: i64) {
        if let (Some(key_id), Some(user_id)) = (&self.key_id, &self.authenticated_user_id) {
            state
                .upstream
                .audit_api_key_call(&json!({
                    "key_id": key_id,
                    "user_id": user_id,
                    "method": self.method,
                    "path": "/api/ctrader/trade",
                    "status": status,
                    "duration_ms": chrono::Utc::now().timestamp_millis() - self.start_ms,
                    "user_agent": if self.user_agent.is_empty() { "AI Agent" } else { &self.user_agent },
                }))
                .await;
        }
    }
}
