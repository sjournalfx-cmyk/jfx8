//! In-memory [`Upstream`] mock for tests (no network, fully deterministic).

use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::apikeys::ApiKeyRow;
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;
use crate::upstream::{
    ConnectedAccount, CtraderCandlesRequest, HarvestOutcome, SharedUpstream, Upstream,
    UpstreamResponse,
};

pub use crate::mock_config::MockConfig;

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
    /// Persisted rotated-token calls.
    pub persisted_tokens: Mutex<Vec<crate::upstream::PersistTokenArgs>>,
    /// Lease acquire/release calls `(user_id, acquire)`.
    pub lease_calls: Mutex<Vec<(String, bool)>>,
    /// Recorded lock blocks `(user, portfolio, rule)`.
    pub lock_blocks: Mutex<Vec<(String, String, String)>>,
    /// Recorded agent marks.
    pub agent_marks: Mutex<Vec<Value>>,
    /// Stored idempotency rows.
    pub stored_idempotency: Mutex<Vec<crate::upstream::IdempotencyStoreArgs>>,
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
            persisted_tokens: Mutex::new(Vec::new()),
            lease_calls: Mutex::new(Vec::new()),
            lock_blocks: Mutex::new(Vec::new()),
            agent_marks: Mutex::new(Vec::new()),
            stored_idempotency: Mutex::new(Vec::new()),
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

    async fn ctrader_token_row(&self, _user_id: &str) -> Result<Option<Value>, String> {
        let cfg = self.config.lock().unwrap();
        if let Some(err) = &cfg.ctrader_token_error {
            return Err(err.clone());
        }
        Ok(cfg.ctrader_token_row.clone())
    }

    async fn legacy_refresh_token(&self, _user_id: &str) -> Result<String, String> {
        Ok(self.config.lock().unwrap().legacy_refresh.clone())
    }

    async fn set_refresh_lease(&self, user_id: &str, acquire: bool) -> Result<bool, String> {
        self.lease_calls
            .lock()
            .unwrap()
            .push((user_id.to_string(), acquire));
        if !acquire {
            return Ok(true);
        }
        Ok(self.config.lock().unwrap().lease_granted)
    }

    async fn persist_rotated_token(
        &self,
        args: &crate::upstream::PersistTokenArgs,
    ) -> Result<(), String> {
        self.persisted_tokens.lock().unwrap().push(args.clone());
        let cfg = self.config.lock().unwrap();
        match &cfg.persist_error {
            Some(err) => Err(err.clone()),
            None => Ok(()),
        }
    }

    async fn portfolio_rows(&self, _user_id: &str) -> Result<Option<Vec<Value>>, String> {
        Ok(self.config.lock().unwrap().portfolio_rows.clone())
    }

    async fn portfolio_locks_strict(
        &self,
        _user_id: &str,
        portfolio_id: &str,
    ) -> Result<Option<Value>, String> {
        let cfg = self.config.lock().unwrap();
        if cfg.locks_error {
            return Err("rest 500".to_string());
        }
        Ok(cfg
            .locks_by_portfolio
            .get(portfolio_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn user_timezone(&self, _user_id: &str) -> Result<String, String> {
        Ok(self.config.lock().unwrap().user_timezone.clone())
    }

    async fn lookup_idempotency(&self, _key: &str) -> Option<Value> {
        self.config.lock().unwrap().idempotency_row.clone()
    }

    async fn store_idempotency(&self, args: &crate::upstream::IdempotencyStoreArgs) {
        self.stored_idempotency.lock().unwrap().push(args.clone());
    }

    async fn record_lock_block(&self, user_id: &str, portfolio_id: &str, rule: &str) {
        self.lock_blocks.lock().unwrap().push((
            user_id.to_string(),
            portfolio_id.to_string(),
            rule.to_string(),
        ));
    }

    async fn record_agent_mark(&self, row: &Value) {
        self.agent_marks.lock().unwrap().push(row.clone());
    }

    async fn service_config_get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.config.lock().unwrap().service_config.get(key).cloned())
    }

    async fn service_config_set(&self, key: &str, value: &str) -> Result<(), String> {
        self.config
            .lock()
            .unwrap()
            .service_config
            .insert(key.to_string(), value.to_string());
        Ok(())
    }
}
