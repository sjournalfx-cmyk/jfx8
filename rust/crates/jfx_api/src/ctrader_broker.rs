//! cTrader broker abstraction: **every** broker call goes through
//! [`CtraderBroker`]/[`BrokerSession`].
//!
//! The TS handlers open `wss://{demo,live}.ctraderapi.com:5036` sessions
//! inline (`openCtraderSession`). The Rust port keeps that protocol behind a
//! trait so route tests inject `MockCtraderBroker` and never touch a broker —
//! this code places *real trades*, so tests must be incapable of doing so.
//! The production implementation is [`ReqwestCtraderBroker`] (token HTTP)
//! plus `WsBrokerSession` (WebSocket JSON protocol, `ctrader_ws.rs`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

/// Parameters for opening a broker session (mirrors `openCtraderSession`).
#[derive(Debug, Clone)]
pub struct SessionOpen {
    /// Demo host when `true`, live host when `false`.
    pub is_demo: bool,
    /// Trader account to authorize (skipped when `None`/0, app-auth only).
    pub account_id: Option<i64>,
    /// User access token for account auth.
    pub access_token: String,
    /// OAuth client id.
    pub client_id: String,
    /// OAuth client secret.
    pub client_secret: String,
}

/// One-shot authenticated broker session. `send` resolves with the response
/// payload, or `Err(description)` for `ERROR_RES` (2142) frames — matching
/// the TS `WsSession.send`.
#[async_trait]
pub trait BrokerSession: Send + Sync {
    /// Send one payload and await its correlated response.
    async fn send(&self, payload_type: i64, payload: Value) -> Result<Value, String>;
    /// Close the session (best-effort, idempotent).
    fn close(&self) {}
    /// Send the cTrader heartbeat frame (payloadType 51), best-effort.
    fn heartbeat(&self) {}
    /// Subscribe to unsolicited broker events `(payloadType, payload)`
    /// (spot updates). `None` when the session cannot stream (mock default).
    fn subscribe_events(&self) -> Option<tokio::sync::broadcast::Receiver<(i64, Value)>> {
        let _ = self;
        None
    }
}

/// Shared session handle.
pub type SharedSession = Arc<dyn BrokerSession>;

/// Result of a token mint: rotated pair (refresh token is single-use).
#[derive(Debug, Clone)]
pub struct MintedToken {
    /// New access token.
    pub access_token: String,
    /// Rotated refresh token, when the broker returned one.
    pub refresh_token: Option<String>,
    /// Access-token lifetime in seconds (≥60 after clamping, TS semantics).
    pub expires_in_seconds: i64,
}

/// Raw token-endpoint HTTP response (status + parsed body + raw text).
#[derive(Debug, Clone)]
pub struct TokenHttpResponse {
    /// HTTP status.
    pub status: u16,
    /// Parsed JSON body (`{}` when unparseable, mirroring exchange.ts).
    pub body: Value,
    /// Raw body text (exchange.ts falls back to it for error messages).
    pub raw: String,
}

/// Everything the handlers need from cTrader itself.
#[async_trait]
pub trait CtraderBroker: Send + Sync {
    /// Open an app-authenticated (+ optionally account-authenticated) session.
    async fn open_session(&self, req: &SessionOpen) -> Result<SharedSession, String>;

    /// `GET /apps/token?grant_type=authorization_code…` (exchange.ts).
    async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<TokenHttpResponse, String>;

    /// `POST /apps/token` form grant `refresh_token` (refresh.ts).
    async fn refresh_grant(
        &self,
        refresh_token: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<TokenHttpResponse, String>;

    /// Mint via `GET /apps/token?grant_type=refresh_token…`
    /// (`mintAccessToken` in trade.ts / ctraderSession.ts). Bounded to 25s.
    async fn mint(
        &self,
        refresh_token: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<MintedToken, String>;

    /// Spotware Connect REST account list, mapped to the accounts-endpoint
    /// shape (fallback when both WS hosts return nothing).
    async fn accounts_via_rest(&self, access_token: &str) -> Result<Vec<Value>, String>;
}

/// Shared broker handle used in `AppState`.
pub type SharedCtraderBroker = Arc<dyn CtraderBroker>;

/// Production broker: reqwest token HTTP + tungstenite WS sessions.
pub struct ReqwestCtraderBroker {
    client: reqwest::Client,
}

impl ReqwestCtraderBroker {
    /// Build with a default reqwest client.
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

impl Default for ReqwestCtraderBroker {
    fn default() -> Self {
        Self::new()
    }
}

const TOKEN_URL: &str = "https://openapi.ctrader.com/apps/token";
const TOKEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

fn expires_in_seconds(body: &Value) -> i64 {
    let raw = body
        .get("expiresIn")
        .or_else(|| body.get("expires_in"))
        .and_then(Value::as_f64)
        .unwrap_or(f64::NAN);
    if raw.is_finite() {
        (raw as i64).max(60)
    } else {
        300
    }
}

fn token_error_message(body: &Value, status: u16) -> String {
    ["description", "errorCode", "error_description", "error"]
        .iter()
        .find_map(|k| body.get(*k).and_then(Value::as_str))
        .map_or_else(
            || format!("cTrader refresh failed (HTTP {status})"),
            ToString::to_string,
        )
}

#[async_trait]
impl CtraderBroker for ReqwestCtraderBroker {
    async fn open_session(&self, req: &SessionOpen) -> Result<SharedSession, String> {
        crate::ctrader_ws::open_ws_session(req).await
    }

    async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<TokenHttpResponse, String> {
        let url = format!(
            "{TOKEN_URL}?grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&client_secret={}",
            percent_encode(code),
            percent_encode(redirect_uri),
            percent_encode(client_id),
            percent_encode(client_secret),
        );
        let resp = self
            .client
            .get(&url)
            .header("Accept", "application/json")
            .timeout(TOKEN_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let raw = resp.text().await.map_err(|e| e.to_string())?;
        let body = serde_json::from_str(&raw).unwrap_or(serde_json::json!({}));
        Ok(TokenHttpResponse { status, body, raw })
    }

    async fn refresh_grant(
        &self,
        refresh_token: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<TokenHttpResponse, String> {
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ];
        let resp = self
            .client
            .post(TOKEN_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&form)
            .timeout(TOKEN_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let raw = resp.text().await.map_err(|e| e.to_string())?;
        let body = serde_json::from_str(&raw).unwrap_or(serde_json::json!({}));
        Ok(TokenHttpResponse { status, body, raw })
    }

    async fn mint(
        &self,
        refresh_token: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<MintedToken, String> {
        let url = format!(
            "{TOKEN_URL}?grant_type=refresh_token&refresh_token={}&client_id={}&client_secret={}",
            percent_encode(refresh_token),
            percent_encode(client_id),
            percent_encode(client_secret),
        );
        let resp = self
            .client
            .get(&url)
            .header("Accept", "application/json")
            .timeout(TOKEN_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let body: Value = resp.json().await.unwrap_or_else(|_| serde_json::json!({}));
        let access = body
            .get("accessToken")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !(200..300).contains(&status)
            || body.get("errorCode").is_some_and(|v| !v.is_null())
            || access.is_empty()
        {
            return Err(token_error_message(&body, status));
        }
        let refresh = body
            .get("refreshToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        Ok(MintedToken {
            access_token: access,
            refresh_token: refresh,
            expires_in_seconds: expires_in_seconds(&body),
        })
    }

    async fn accounts_via_rest(&self, access_token: &str) -> Result<Vec<Value>, String> {
        let url = format!(
            "https://api.spotware.com/connect/tradingaccounts?access_token={}",
            percent_encode(access_token)
        );
        let resp = self
            .client
            .get(&url)
            .timeout(TOKEN_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("rest: HTTP {}", resp.status().as_u16()));
        }
        let body: Value = resp.json().await.unwrap_or_else(|_| serde_json::json!({}));
        let list = body
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(list
            .iter()
            .filter_map(crate::ctrader::map_rest_account)
            .collect())
    }
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_clamps_like_ts() {
        assert_eq!(
            expires_in_seconds(&serde_json::json!({"expiresIn": 10})),
            60
        );
        assert_eq!(
            expires_in_seconds(&serde_json::json!({"expires_in": 3600})),
            3600
        );
        assert_eq!(expires_in_seconds(&serde_json::json!({})), 300);
    }
}
