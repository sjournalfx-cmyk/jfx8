//! `reqwest` production implementation of [`crate::upstream::Upstream`].

use async_trait::async_trait;
use serde_json::Value;

use crate::apikeys::ApiKeyRow;
use crate::ctrader_broker::{ReqwestCtraderBroker, SharedCtraderBroker};
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;
use crate::upstream::{
    ConnectedAccount, CtraderCandlesRequest, HarvestOutcome, IdempotencyStoreArgs,
    PersistTokenArgs, Upstream, UpstreamResponse,
};

/// `reqwest`-backed production upstream.
#[derive(Clone)]
pub struct ReqwestUpstream {
    pub(crate) client: reqwest::Client,
    pub(crate) supabase_url: String,
    pub(crate) anon_key: String,
    pub(crate) service_key: String,
    pub(crate) ctrader_client_id: String,
    pub(crate) ctrader_client_secret: String,
    pub(crate) broker: SharedCtraderBroker,
}

fn env_trim(name: &str) -> String {
    std::env::var(name)
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

impl ReqwestUpstream {
    /// Build with the given Supabase coordinates (from [`crate::config::Config`]).
    ///
    /// The cTrader OAuth credentials default to `CTRADER_CLIENT_ID` /
    /// `CTRADER_CLIENT_SECRET` so entrypoints that construct this directly
    /// (the Vercel function in `api/rs.rs`) get live candles without extra
    /// wiring; [`Self::with_ctrader`] overrides them explicitly.
    #[must_use]
    pub fn new(supabase_url: &str, anon_key: &str, service_key: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            supabase_url: supabase_url.trim_end_matches('/').to_string(),
            anon_key: anon_key.to_string(),
            service_key: service_key.to_string(),
            ctrader_client_id: env_trim("CTRADER_CLIENT_ID"),
            ctrader_client_secret: env_trim("CTRADER_CLIENT_SECRET"),
            broker: std::sync::Arc::new(ReqwestCtraderBroker::new()),
        }
    }

    /// Attach the cTrader OAuth credentials used by live candles/symbols.
    #[must_use]
    pub fn with_ctrader(mut self, client_id: &str, client_secret: &str) -> Self {
        self.ctrader_client_id = client_id.trim().to_string();
        self.ctrader_client_secret = client_secret.trim().to_string();
        self
    }

    /// Inject a broker implementation (tests use `MockCtraderBroker`).
    #[must_use]
    pub fn with_broker(mut self, broker: SharedCtraderBroker) -> Self {
        self.broker = broker;
        self
    }
}

#[async_trait]
impl Upstream for ReqwestUpstream {
    async fn supabase_get_user(&self, token: &str) -> Result<String, ()> {
        if self.supabase_url.is_empty() || self.anon_key.is_empty() {
            return Err(());
        }
        let resp = self
            .client
            .get(format!(
                "{}/auth/v1/user",
                self.supabase_url.trim_end_matches('/')
            ))
            .header("apikey", &self.anon_key)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        let value: Value = resp.json().await.map_err(|_| ())?;
        value
            .get("id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or(())
    }

    async fn rpc_consume_rate_limit(
        &self,
        key: &str,
        limit: i64,
        window_seconds: i64,
    ) -> Result<Option<RpcRateLimit>, ()> {
        if self.supabase_url.is_empty() || self.service_key.is_empty() {
            return Err(());
        }
        let resp = self
            .client
            .post(format!(
                "{}/rest/v1/rpc/consume_proxy_rate_limit",
                self.supabase_url.trim_end_matches('/')
            ))
            .headers(self.service_headers())
            .json(&serde_json::json!({
                "p_key": key, "p_limit": limit, "p_window_seconds": window_seconds
            }))
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        let value: Value = resp.json().await.map_err(|_| ())?;
        let row = value
            .as_array()
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or(Value::Null);
        Ok(Some(RpcRateLimit {
            allowed: row.get("allowed").and_then(Value::as_bool).unwrap_or(false),
            retry_after_seconds: row
                .get("retry_after_seconds")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        }))
    }

    async fn fetch_api_key_row(&self, key_hash: &str) -> Result<Option<ApiKeyRow>, ()> {
        let full = format!(
            "/rest/v1/api_keys?key_hash=eq.{key_hash}&select=id,user_id,scopes,expires_at,status,revoked_at"
        );
        let minimal =
            format!("/rest/v1/api_keys?key_hash=eq.{key_hash}&select=id,user_id,scopes,expires_at");
        for path in [full, minimal] {
            let resp = self.rest_get(&path).await.map_err(|_| ())?;
            if !resp.is_ok() {
                continue;
            }
            let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
            if let Some(first) = rows.as_array().and_then(|a| a.first()) {
                return Ok(Some(ApiKeyRow::from_json(first)));
            }
            return Ok(None);
        }
        Ok(None)
    }

    async fn rpc_consume_api_key_rate_limit(
        &self,
        user_id: &str,
        key_id: &str,
    ) -> Result<bool, ()> {
        let resp = self
            .client
            .post(format!(
                "{}/rest/v1/rpc/consume_api_key_rate_limit",
                self.supabase_url.trim_end_matches('/')
            ))
            .headers(self.service_headers())
            .json(&serde_json::json!({ "p_user_id": user_id, "p_key_id": key_id }))
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        let value: Value = resp.json().await.unwrap_or(Value::Null);
        Ok(value.as_bool().unwrap_or(true))
    }

    async fn touch_api_key(&self, key_id: &str) {
        let _ = self
            .client
            .patch(format!(
                "{}/rest/v1/api_keys?id=eq.{key_id}",
                self.supabase_url.trim_end_matches('/')
            ))
            .headers(self.service_headers())
            .json(&serde_json::json!({ "last_used_at": chrono::Utc::now().to_rfc3339() }))
            .send()
            .await;
    }

    async fn audit_api_key_call(&self, row: &Value) {
        let _ = self
            .client
            .post(format!(
                "{}/rest/v1/api_key_audit",
                self.supabase_url.trim_end_matches('/')
            ))
            .headers(self.service_headers())
            .json(row)
            .send()
            .await;
    }

    async fn fetch_candle_series(
        &self,
        symbol: &str,
        timeframe: &str,
    ) -> Result<Option<Value>, String> {
        let path = format!(
            "/rest/v1/candle_series?symbol=eq.{symbol}&timeframe=eq.{timeframe}&select=symbol,timeframe,bars,bar_count,last_bar_time,digits,updated_at&limit=1"
        );
        let resp = self.rest_get(&path).await?;
        if !resp.is_ok() {
            return Err(String::from_utf8_lossy(&resp.body).to_string());
        }
        let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
        Ok(rows.as_array().and_then(|a| a.first()).cloned())
    }

    async fn fetch_ff_calendar(&self) -> Result<Vec<Value>, ()> {
        let resp = self
            .client
            .get("https://nfs.faireconomy.media/ff_calendar_thisweek.json")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .header("Accept", "application/json, text/plain, */*")
            .timeout(std::time::Duration::from_secs(25))
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        let value: Value = resp.json().await.map_err(|_| ())?;
        Ok(value.as_array().cloned().unwrap_or_default())
    }

    async fn get_proxy(&self, url: &str) -> Result<UpstreamResponse, String> {
        let resp = self
            .client
            .get(url)
            .timeout(std::time::Duration::from_secs(25))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::collect(resp).await
    }

    async fn post_proxy(
        &self,
        url: &str,
        api_key: &str,
        body: &Value,
    ) -> Result<UpstreamResponse, String> {
        let resp = self
            .client
            .post(url)
            .bearer_auth(api_key)
            .json(body)
            .timeout(std::time::Duration::from_secs(50))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::collect(resp).await
    }

    async fn transcribe_proxy(
        &self,
        api_key: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<UpstreamResponse, String> {
        let resp = self
            .client
            .post("https://api.openai.com/v1/audio/transcriptions")
            .bearer_auth(api_key)
            .header("Content-Type", content_type)
            .body(body)
            .timeout(std::time::Duration::from_secs(55))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        Self::collect(resp).await
    }

    async fn load_ctrader_connection(
        &self,
        user_id: &str,
    ) -> Result<Option<ConnectedAccount>, String> {
        crate::ctrader_live::load_connection(
            self,
            &*self.broker,
            &self.ctrader_client_id,
            &self.ctrader_client_secret,
            user_id,
        )
        .await
    }

    async fn ctrader_candles(&self, req: &CtraderCandlesRequest) -> Result<Vec<Bar>, String> {
        crate::ctrader_live::candles(
            &*self.broker,
            &self.ctrader_client_id,
            &self.ctrader_client_secret,
            req,
        )
        .await
    }

    async fn ctrader_symbols(
        &self,
        account_id: i64,
        is_demo: bool,
        access_token: &str,
    ) -> Result<Vec<Value>, String> {
        crate::ctrader_live::symbols(
            &*self.broker,
            &self.ctrader_client_id,
            &self.ctrader_client_secret,
            account_id,
            is_demo,
            access_token,
        )
        .await
    }

    async fn harvest_tick(&self) -> Result<HarvestOutcome, String> {
        Err("harvest tick requires runtime config and broker context".to_string())
    }

    async fn harvest_tick_with(
        &self,
        config: &crate::Config,
        broker: &dyn crate::ctrader_broker::CtraderBroker,
    ) -> Result<HarvestOutcome, String> {
        crate::ctrader_harvester::run_harvest_tick(self, broker, config).await
    }

    async fn harvest_recent_claims(&self, minutes: i64) -> Result<bool, String> {
        crate::ctrader_store::harvest_recent_claims(self, minutes).await
    }

    async fn harvest_seed_queue(&self, rows: &[Value]) -> Result<(), String> {
        crate::ctrader_store::harvest_seed_queue(self, rows).await
    }

    async fn harvest_claim_jobs(
        &self,
        limit: i64,
    ) -> Result<Vec<crate::upstream::HarvestJob>, String> {
        crate::ctrader_store::harvest_claim_jobs(self, limit).await
    }

    async fn harvest_mark_job(&self, id: &Value, status: &str) -> Result<(), String> {
        crate::ctrader_store::harvest_mark_job(self, id, status).await
    }

    async fn harvest_remaining(&self) -> Result<i64, String> {
        crate::ctrader_store::harvest_remaining(self).await
    }

    async fn harvest_upsert_candle_series(&self, row: &Value) -> Result<(), String> {
        crate::ctrader_store::harvest_upsert_candle_series(self, row).await
    }

    async fn ctrader_token_row(&self, user_id: &str) -> Result<Option<Value>, String> {
        crate::ctrader_store::ctrader_token_row(self, user_id).await
    }

    async fn legacy_refresh_token(&self, user_id: &str) -> Result<String, String> {
        crate::ctrader_store::legacy_refresh_token(self, user_id).await
    }

    async fn set_refresh_lease(&self, user_id: &str, acquire: bool) -> Result<bool, String> {
        crate::ctrader_store::set_refresh_lease(self, user_id, acquire).await
    }

    async fn persist_rotated_token(&self, args: &PersistTokenArgs) -> Result<(), String> {
        crate::ctrader_store_persist::persist_rotated_token(self, args).await
    }

    async fn portfolio_rows(&self, user_id: &str) -> Result<Option<Vec<Value>>, String> {
        crate::ctrader_store::portfolio_rows(self, user_id).await
    }

    async fn portfolio_locks_strict(
        &self,
        user_id: &str,
        portfolio_id: &str,
    ) -> Result<Option<Value>, String> {
        crate::ctrader_store::portfolio_locks_strict(self, user_id, portfolio_id).await
    }

    async fn user_timezone(&self, user_id: &str) -> Result<String, String> {
        crate::ctrader_store::user_timezone(self, user_id).await
    }

    async fn lookup_idempotency(&self, key: &str) -> Option<Value> {
        crate::ctrader_store::lookup_idempotency(self, key).await
    }

    async fn store_idempotency(&self, args: &IdempotencyStoreArgs) {
        crate::ctrader_store::store_idempotency(self, args).await;
    }

    async fn record_lock_block(&self, user_id: &str, portfolio_id: &str, rule: &str) {
        crate::ctrader_store::record_lock_block(self, user_id, portfolio_id, rule).await;
    }

    async fn service_config_get(&self, key: &str) -> Result<Option<String>, String> {
        crate::ctrader_store::service_config_get(self, key).await
    }

    async fn service_config_set(&self, key: &str, value: &str) -> Result<(), String> {
        crate::ctrader_store::service_config_set(self, key, value).await
    }

    async fn record_agent_mark(&self, row: &Value) {
        crate::ctrader_store::record_agent_mark(self, row).await;
    }

    async fn delete_ctrader_token(&self, user_id: &str) {
        let _ = self
            .client
            .request(
                reqwest::Method::DELETE,
                format!(
                    "{}/rest/v1/user_ctrader_tokens?user_id=eq.{}",
                    self.supabase_url.trim_end_matches('/'),
                    urlencoding_simple(user_id)
                ),
            )
            .headers(self.service_headers())
            .send()
            .await;
    }
}

pub(crate) fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Minimal percent-encoding for a single query value (user ids are UUIDs).
pub(crate) fn urlencoding_simple(value: &str) -> String {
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
