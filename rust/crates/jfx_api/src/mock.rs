//! In-memory [`Upstream`] mock for tests (no network, fully deterministic).

use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::apikeys::ApiKeyRow;
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;
use crate::upstream::{
    ConnectedAccount, CtraderCandlesRequest, HarvestOutcome, SharedUpstream, Upstream,
    UpstreamResponse,
};

/// Configurable behaviour knobs for [`MockUpstream`].
#[derive(Debug, Clone)]
pub struct MockConfig {
    /// User id returned by `supabase_get_user` (`Err` when `None`).
    pub auth_user: Option<String>,
    /// RPC rate-limit result (`None` → transport error → degraded local).
    pub rpc_rate_limit: Option<RpcRateLimit>,
    /// API-key row returned by lookup.
    pub api_key_row: Option<ApiKeyRow>,
    /// API-key RPC outcome (`Err(())` → 503).
    pub api_key_rpc: Result<bool, ()>,
    /// Shared candle series row.
    pub candle_series: Option<Value>,
    /// FF calendar raw items.
    pub ff_items: Vec<Value>,
    /// Proxy response for GET proxies.
    pub proxy_response: UpstreamResponse,
    /// Proxy response for POST proxies.
    pub post_response: UpstreamResponse,
    /// Transcription proxy response.
    pub transcribe_response: UpstreamResponse,
    /// Connected cTrader grant.
    pub ctrader_connection: Option<ConnectedAccount>,
    /// Broker symbols for agent candles.
    pub ctrader_symbols: Vec<Value>,
    /// Broker bars (returned on every fetch; empty simulates the retry path).
    pub ctrader_bars: Vec<Bar>,
    /// Bars returned on the *second* fetch (retry path test).
    pub ctrader_bars_retry: Option<Vec<Bar>>,
    /// Harvest tick outcome.
    pub harvest_outcome: HarvestOutcome,
    /// Error message for `harvest_tick`.
    pub harvest_error: Option<String>,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            auth_user: Some("user-1".to_string()),
            rpc_rate_limit: None,
            api_key_row: None,
            api_key_rpc: Ok(true),
            candle_series: Some(json!({
                "symbol": "EURUSD", "timeframe": "H1", "bar_count": 2,
                "last_bar_time": 1700003600, "digits": 5,
                "updated_at": "2999-01-01T00:00:00Z",
                "bars": [
                    {"time": 1700000000, "open": 1.08, "high": 1.09, "low": 1.07, "close": 1.085},
                    {"time": 1700003600, "open": 1.085, "high": 1.095, "low": 1.08, "close": 1.09}
                ]
            })),
            ff_items: vec![json!({
                "title": "CPI m/m", "country": "USD", "date": "2026-12-10T13:30:00Z",
                "impact": "High", "forecast": "0.2%", "previous": "0.3%", "actual": ""
            })],
            proxy_response: UpstreamResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: br#"{"ok":true}"#.to_vec(),
            },
            post_response: UpstreamResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: br#"{"choices":[]}"#.to_vec(),
            },
            transcribe_response: UpstreamResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: br#"{"text":"hello"}"#.to_vec(),
            },
            ctrader_connection: Some(ConnectedAccount {
                access_token: "tok".to_string(),
                default_account_id: 42,
                default_is_demo: true,
            }),
            ctrader_symbols: vec![
                json!({"symbolId": 1, "symbolName": "EURUSD", "digits": 5}),
                json!({"symbolId": 2, "symbolName": "EURUSDm", "digits": 5}),
                json!({"symbolId": 3, "symbolName": "USDJPY", "digits": 3}),
            ],
            ctrader_bars: vec![Bar {
                time: 1_700_000_000,
                open: 1.08,
                high: 1.09,
                low: 1.07,
                close: 1.085,
            }],
            ctrader_bars_retry: None,
            harvest_outcome: HarvestOutcome {
                processed: 3,
                remaining: 40,
                errors: Vec::new(),
                time_capped: false,
                note: None,
            },
            harvest_error: None,
        }
    }
}

/// Mock upstream recording side-effect calls.
pub struct MockUpstream {
    /// Behaviour knobs.
    pub config: Mutex<MockConfig>,
    /// API-key audit rows written.
    pub audits: Mutex<Vec<Value>>,
    /// Deleted cTrader token user ids.
    pub deleted_tokens: Mutex<Vec<String>>,
    /// Touched API-key ids.
    pub touched_keys: Mutex<Vec<String>>,
    /// cTrader candle fetch count.
    pub candle_fetches: Mutex<i64>,
}

impl MockUpstream {
    /// New mock with default behaviour.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(MockConfig::default())
    }

    /// New mock with explicit behaviour.
    #[must_use]
    pub fn with_config(config: MockConfig) -> Self {
        Self {
            config: Mutex::new(config),
            audits: Mutex::new(Vec::new()),
            deleted_tokens: Mutex::new(Vec::new()),
            touched_keys: Mutex::new(Vec::new()),
            candle_fetches: Mutex::new(0),
        }
    }

    /// Wrap in the shared handle type.
    #[must_use]
    pub fn shared(self) -> SharedUpstream {
        std::sync::Arc::new(self)
    }
}

impl Default for MockUpstream {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Upstream for MockUpstream {
    async fn supabase_get_user(&self, _token: &str) -> Result<String, ()> {
        self.config.lock().unwrap().auth_user.clone().ok_or(())
    }

    async fn rpc_consume_rate_limit(
        &self,
        _key: &str,
        _limit: i64,
        _window_seconds: i64,
    ) -> Result<Option<RpcRateLimit>, ()> {
        Ok(self.config.lock().unwrap().rpc_rate_limit.clone())
    }

    async fn fetch_api_key_row(&self, _key_hash: &str) -> Result<Option<ApiKeyRow>, ()> {
        Ok(self.config.lock().unwrap().api_key_row.clone())
    }

    async fn rpc_consume_api_key_rate_limit(
        &self,
        _user_id: &str,
        _key_id: &str,
    ) -> Result<bool, ()> {
        self.config.lock().unwrap().api_key_rpc
    }

    async fn touch_api_key(&self, key_id: &str) {
        self.touched_keys.lock().unwrap().push(key_id.to_string());
    }

    async fn audit_api_key_call(&self, row: &Value) {
        self.audits.lock().unwrap().push(row.clone());
    }

    async fn fetch_candle_series(
        &self,
        _symbol: &str,
        _timeframe: &str,
    ) -> Result<Option<Value>, String> {
        Ok(self.config.lock().unwrap().candle_series.clone())
    }

    async fn fetch_ff_calendar(&self) -> Result<Vec<Value>, ()> {
        Ok(self.config.lock().unwrap().ff_items.clone())
    }

    async fn get_proxy(&self, _url: &str) -> Result<UpstreamResponse, String> {
        Ok(self.config.lock().unwrap().proxy_response.clone())
    }

    async fn post_proxy(
        &self,
        _url: &str,
        _api_key: &str,
        _body: &Value,
    ) -> Result<UpstreamResponse, String> {
        Ok(self.config.lock().unwrap().post_response.clone())
    }

    async fn transcribe_proxy(
        &self,
        _api_key: &str,
        _content_type: &str,
        _body: Vec<u8>,
    ) -> Result<UpstreamResponse, String> {
        Ok(self.config.lock().unwrap().transcribe_response.clone())
    }

    async fn load_ctrader_connection(
        &self,
        _user_id: &str,
    ) -> Result<Option<ConnectedAccount>, String> {
        Ok(self.config.lock().unwrap().ctrader_connection.clone())
    }

    async fn ctrader_candles(&self, _req: &CtraderCandlesRequest) -> Result<Vec<Bar>, String> {
        let mut fetches = self.candle_fetches.lock().unwrap();
        *fetches += 1;
        let cfg = self.config.lock().unwrap();
        if *fetches == 1 {
            Ok(cfg.ctrader_bars.clone())
        } else {
            Ok(cfg
                .ctrader_bars_retry
                .clone()
                .unwrap_or_else(|| cfg.ctrader_bars.clone()))
        }
    }

    async fn ctrader_symbols(
        &self,
        _account_id: i64,
        _is_demo: bool,
    ) -> Result<Vec<Value>, String> {
        Ok(self.config.lock().unwrap().ctrader_symbols.clone())
    }

    async fn harvest_tick(&self) -> Result<HarvestOutcome, String> {
        let cfg = self.config.lock().unwrap();
        if let Some(message) = &cfg.harvest_error {
            return Err(message.clone());
        }
        Ok(cfg.harvest_outcome.clone())
    }

    async fn delete_ctrader_token(&self, user_id: &str) {
        self.deleted_tokens
            .lock()
            .unwrap()
            .push(user_id.to_string());
    }
}
