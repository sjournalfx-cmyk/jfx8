//! Mock [`CtraderBroker`] for tests — **never touches a real broker**.
//!
//! Records every `send` so tests can assert the exact ProtoOA payloads the
//! handlers would have placed (order type, side, volume cents, account id).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::ctrader::pt;
use crate::ctrader_broker::{
    BrokerSession, CtraderBroker, MintedToken, SessionOpen, SharedCtraderBroker, SharedSession,
    TokenHttpResponse,
};

/// Configurable mock broker behaviour.
#[derive(Debug, Clone)]
pub struct MockBrokerConfig {
    /// Error returned by `open_session`.
    pub open_error: Option<String>,
    /// Raw `ctidTraderAccount` entries for the demo host (2149).
    pub demo_accounts: Vec<Value>,
    /// Raw `ctidTraderAccount` entries for the live host (2149).
    pub live_accounts: Vec<Value>,
    /// REST-fallback accounts (already mapped to endpoint shape).
    pub accounts_rest: Vec<Value>,
    /// Broker symbols (2114).
    pub symbols: Vec<Value>,
    /// Reconcile payload (2124): `{position:[], order:[]}`.
    pub reconcile: Value,
    /// Deals list (2133).
    pub deals: Vec<Value>,
    /// Trader payload (2121) wrapped as `{trader: …}` by the session.
    pub trader: Value,
    /// Trendbars payload (2137).
    pub trendbars: Value,
    /// Per-payload-type errors `(payloadType, message)`.
    pub send_errors: Vec<(i64, String)>,
    /// Token-exchange HTTP response.
    pub exchange_response: TokenHttpResponse,
    /// Refresh-grant HTTP response.
    pub refresh_response: TokenHttpResponse,
    /// Mint outcome.
    pub mint_result: Result<MintedToken, String>,
}

impl Default for MockBrokerConfig {
    fn default() -> Self {
        Self {
            open_error: None,
            demo_accounts: vec![json!({
                "ctidTraderAccountId": 42, "traderLogin": 12345, "isLive": false,
                "server": "Demo", "name": "Demo Account", "depositAssetId": 1,
            })],
            live_accounts: vec![json!({
                "ctidTraderAccountId": 43, "traderLogin": 67890, "isLive": true,
                "server": "Live", "name": "Live Account", "depositAssetId": 2,
            })],
            accounts_rest: vec![json!({
                "ctidTraderAccountId": 42, "login": "12345", "server": "Demo",
                "isDemo": true, "currency": "USD", "name": "Demo #12345",
                "depositAssetId": 0,
            })],
            symbols: vec![
                json!({ "symbolId": 1, "symbolName": "EURUSD", "digits": 5 }),
                json!({ "symbolId": 2, "symbolName": "EURUSDm", "digits": 5 }),
                json!({ "symbolId": 3, "symbolName": "USDJPY", "digits": 3 }),
            ],
            reconcile: json!({ "position": [], "order": [] }),
            deals: Vec::new(),
            trader: json!({
                "balance": 100_000, "equity": 100_500, "margin": 1000,
                "depositAssetId": 2, "swapFree": true, "traderLogin": 12345,
                "brokerName": "Broker",
            }),
            trendbars: json!({ "trendbar": [] }),
            send_errors: Vec::new(),
            exchange_response: TokenHttpResponse {
                status: 200,
                body: json!({
                    "accessToken": "exchanged-access",
                    "refreshToken": "exchanged-refresh",
                    "expiresIn": 1800,
                }),
                raw: "{}".to_string(),
            },
            refresh_response: TokenHttpResponse {
                status: 200,
                body: json!({
                    "accessToken": "refreshed-access",
                    "refreshToken": "refreshed-refresh",
                    "expiresIn": 1800,
                }),
                raw: "{}".to_string(),
            },
            mint_result: Ok(MintedToken {
                access_token: "minted-access".to_string(),
                refresh_token: Some("minted-refresh".to_string()),
                expires_in_seconds: 1800,
            }),
        }
    }
}

/// Mock broker recording all sends.
pub struct MockCtraderBroker {
    /// Behaviour knobs.
    pub config: Arc<Mutex<MockBrokerConfig>>,
    /// Every `(payloadType, payload)` sent, in order.
    pub sent: Arc<Mutex<Vec<(i64, Value)>>>,
    /// Sessions opened.
    pub opens: Arc<Mutex<i64>>,
}

impl MockCtraderBroker {
    /// New mock with default behaviour.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(MockBrokerConfig::default())
    }

    /// New mock with explicit behaviour.
    #[must_use]
    pub fn with_config(config: MockBrokerConfig) -> Self {
        Self {
            config: Arc::new(Mutex::new(config)),
            sent: Arc::new(Mutex::new(Vec::new())),
            opens: Arc::new(Mutex::new(0)),
        }
    }

    /// Wrap a cloneable handle (keeps the recording Arcs reachable).
    #[must_use]
    pub fn shared(&self) -> SharedCtraderBroker {
        Arc::new(MockCtraderBroker {
            config: Arc::clone(&self.config),
            sent: Arc::clone(&self.sent),
            opens: Arc::clone(&self.opens),
        })
    }

    /// All recorded sends for one payload type.
    #[must_use]
    pub fn sent_of(&self, payload_type: i64) -> Vec<Value> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(ptype, _)| *ptype == payload_type)
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

impl Default for MockCtraderBroker {
    fn default() -> Self {
        Self::new()
    }
}

/// Mock session bound to its broker config + recorder.
pub struct MockBrokerSession {
    is_demo: bool,
    config: Arc<Mutex<MockBrokerConfig>>,
    sent: Arc<Mutex<Vec<(i64, Value)>>>,
    closed: Arc<Mutex<bool>>,
}

#[async_trait]
impl BrokerSession for MockBrokerSession {
    async fn send(&self, payload_type: i64, payload: Value) -> Result<Value, String> {
        self.sent
            .lock()
            .unwrap()
            .push((payload_type, payload.clone()));
        let cfg = self.config.lock().unwrap().clone();
        if let Some((_, message)) = cfg
            .send_errors
            .iter()
            .find(|(ptype, _)| *ptype == payload_type)
        {
            return Err(message.clone());
        }
        Ok(match payload_type {
            pt::GET_ACCOUNTS_BY_TOKEN_REQ => json!({
                "ctidTraderAccount": if self.is_demo { cfg.demo_accounts } else { cfg.live_accounts }
            }),
            pt::SYMBOLS_LIST_REQ => json!({ "symbol": cfg.symbols }),
            pt::RECONCILE_REQ => cfg.reconcile,
            pt::DEAL_LIST_REQ => json!({ "deal": cfg.deals }),
            pt::TRADER_REQ => json!({ "trader": cfg.trader }),
            pt::GET_TRENDBARS_REQ => cfg.trendbars,
            _ => json!({ "ok": true }),
        })
    }

    fn close(&self) {
        if let Ok(mut flag) = self.closed.lock() {
            *flag = true;
        }
    }
}

#[async_trait]
impl CtraderBroker for MockCtraderBroker {
    async fn open_session(&self, req: &SessionOpen) -> Result<SharedSession, String> {
        *self.opens.lock().unwrap() += 1;
        let cfg = self.config.lock().unwrap().clone();
        if let Some(err) = &cfg.open_error {
            return Err(err.clone());
        }
        Ok(Arc::new(MockBrokerSession {
            is_demo: req.is_demo,
            config: Arc::clone(&self.config),
            sent: Arc::clone(&self.sent),
            closed: Arc::new(Mutex::new(false)),
        }))
    }

    async fn exchange_code(
        &self,
        _code: &str,
        _redirect_uri: &str,
        _client_id: &str,
        _client_secret: &str,
    ) -> Result<TokenHttpResponse, String> {
        Ok(self.config.lock().unwrap().exchange_response.clone())
    }

    async fn refresh_grant(
        &self,
        _refresh_token: &str,
        _client_id: &str,
        _client_secret: &str,
    ) -> Result<TokenHttpResponse, String> {
        Ok(self.config.lock().unwrap().refresh_response.clone())
    }

    async fn mint(
        &self,
        _refresh_token: &str,
        _client_id: &str,
        _client_secret: &str,
    ) -> Result<MintedToken, String> {
        self.config.lock().unwrap().mint_result.clone()
    }

    async fn accounts_via_rest(&self, _access_token: &str) -> Result<Vec<Value>, String> {
        Ok(self.config.lock().unwrap().accounts_rest.clone())
    }
}
