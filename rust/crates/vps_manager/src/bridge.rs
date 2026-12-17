//! MT5 bridge client behind a trait.
//!
//! `proxy_to_bridge` (Python) is the only way handlers talk to the bridge:
//! GET/POST `{MT5_BRIDGE_URL}{path}` with a 30s timeout; bridge `>= 400`
//! becomes `HTTPException(status, resp.text)`; transport errors become
//! `503 "MT5 bridge unreachable: .."`; a non-JSON 200 body raises unhandled
//! (plain 500 in Rust too — see [`crate::error`]).
//!
//! Two further bridge-adjacent calls exist in Python and are also trait
//! methods so tests never touch the network:
//!
//! * `check_bridge_health` — synchronous `GET /health` with a 5s timeout,
//!   returning `{reachable, status_code}` or `{reachable:false, error}`.
//! * the sync edge-function POST inside `broker_sync` — transport errors
//!   there are caught separately (`auth_failed` + 503), so the trait returns
//!   the raw status on any HTTP response and a plain `Err(String)` only for
//!   transport/header failures.

use async_trait::async_trait;
use serde_json::Value;

use crate::config::Config;

/// Failures of a bridge proxy call, mapped to responses by `crate::error`.
#[derive(Debug, Clone, thiserror::Error)]
pub enum BridgeError {
    /// Bridge answered `>= 400`; the raw response text is the detail.
    #[error("bridge HTTP {status}: {body}")]
    Http {
        /// Bridge HTTP status code.
        status: u16,
        /// Raw bridge response body text.
        body: String,
    },
    /// Transport failure reaching the bridge.
    #[error("bridge unreachable: {0}")]
    Unreachable(String),
    /// Bridge answered 200 with a non-JSON body (unhandled in Python).
    #[error("bridge returned non-JSON body: {0}")]
    InvalidJson(String),
}

/// Result of the diagnostics-style bridge health probe.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeHealth {
    /// True only when the bridge answered 200.
    pub reachable: bool,
    /// HTTP status when the bridge answered at all.
    pub status_code: Option<u16>,
    /// Transport error text when unreachable.
    pub error: Option<String>,
}

impl BridgeHealth {
    /// Render as the Python dict (`status_code` xor `error` key).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("reachable".to_string(), Value::Bool(self.reachable));
        if let Some(code) = self.status_code {
            map.insert("status_code".to_string(), Value::from(code));
        }
        if let Some(error) = &self.error {
            map.insert("error".to_string(), Value::String(error.clone()));
        }
        Value::Object(map)
    }
}

/// The MT5 bridge (and the Supabase sync edge function) behind one trait.
#[async_trait]
pub trait BridgeClient: Send + Sync {
    /// GET/POST a bridge path (already percent-encoded by the caller),
    /// returning the parsed JSON body verbatim.
    async fn proxy(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BridgeError>;

    /// Diagnostics health probe (`GET {base}/health`, 5s timeout).
    async fn bridge_health(&self) -> BridgeHealth;

    /// POST the sync payload to `{SUPABASE_URL}/functions/v1/sync-trades`
    /// with `Sync-Key` and (when present) `Authorization: Bearer <jwt>`
    /// headers. Returns the HTTP status on any response; transport and
    /// invalid-header failures return `Err`.
    async fn post_edge(
        &self,
        payload: &Value,
        sync_key: &str,
        id_token: Option<&str>,
    ) -> Result<u16, String>;
}

/// Shared bridge handle stored in app state.
pub type SharedBridge = std::sync::Arc<dyn BridgeClient>;

/// Production bridge client (reqwest, rustls).
pub struct ReqwestBridge {
    base_url: String,
    sync_url: String,
    client: reqwest::Client,
    health_client: reqwest::Client,
}

impl ReqwestBridge {
    /// Build from config (30s proxy/sync timeouts, 5s health timeout).
    #[must_use]
    pub fn new(config: &Config) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let health_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url: config.mt5_bridge_url.clone(),
            sync_url: config.sync_edge_function_url(),
            client,
            health_client,
        }
    }
}

fn header_value(value: &str) -> Result<reqwest::header::HeaderValue, String> {
    reqwest::header::HeaderValue::try_from(value)
        .map_err(|err| format!("invalid header value: {err}"))
}

#[async_trait]
impl BridgeClient for ReqwestBridge {
    async fn proxy(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BridgeError> {
        let url = format!("{}{}", self.base_url, path);
        let request = match method {
            "GET" => self.client.get(&url),
            "POST" => self.client.post(&url).json(body.unwrap_or(&Value::Null)),
            _ => {
                return Err(BridgeError::Unreachable(format!(
                    "unsupported method {method}"
                )))
            }
        };
        let resp = request
            .send()
            .await
            .map_err(|err| BridgeError::Unreachable(err.to_string()))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let text = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Http { status, body: text });
        }
        resp.json::<Value>()
            .await
            .map_err(|err| BridgeError::InvalidJson(err.to_string()))
    }

    async fn bridge_health(&self) -> BridgeHealth {
        let url = format!("{}/health", self.base_url);
        match self.health_client.get(&url).send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                BridgeHealth {
                    reachable: code == 200,
                    status_code: Some(code),
                    error: None,
                }
            }
            Err(err) => BridgeHealth {
                reachable: false,
                status_code: None,
                error: Some(err.to_string()),
            },
        }
    }

    async fn post_edge(
        &self,
        payload: &Value,
        sync_key: &str,
        id_token: Option<&str>,
    ) -> Result<u16, String> {
        let mut request = self
            .client
            .post(&self.sync_url)
            .header("Sync-Key", header_value(sync_key)?)
            .json(payload);
        if let Some(token) = id_token {
            let auth = format!("Bearer {token}");
            request = request.header("Authorization", header_value(&auth)?);
        }
        let resp = request.send().await.map_err(|err| err.to_string())?;
        Ok(resp.status().as_u16())
    }
}
