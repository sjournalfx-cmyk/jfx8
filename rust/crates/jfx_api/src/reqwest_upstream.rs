//! `reqwest` production implementation of [`crate::upstream::Upstream`].

use async_trait::async_trait;
use serde_json::Value;

use crate::apikeys::ApiKeyRow;
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;
use crate::upstream::{
    ConnectedAccount, CtraderCandlesRequest, HarvestOutcome, Upstream, UpstreamResponse,
};

/// `reqwest`-backed production upstream.
#[derive(Debug, Clone)]
pub struct ReqwestUpstream {
    client: reqwest::Client,
    supabase_url: String,
    anon_key: String,
    service_key: String,
}

impl ReqwestUpstream {
    /// Build with the given Supabase coordinates (from [`crate::config::Config`]).
    #[must_use]
    pub fn new(supabase_url: &str, anon_key: &str, service_key: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            supabase_url: supabase_url.trim_end_matches('/').to_string(),
            anon_key: anon_key.to_string(),
            service_key: service_key.to_string(),
        }
    }

    fn service_headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Ok(v) = self.service_key.parse() {
            headers.insert("apikey", v);
        }
        if let Ok(v) = format!("Bearer {}", self.service_key).parse() {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
        headers
    }

    async fn rest_get(&self, path: &str) -> Result<UpstreamResponse, String> {
        let resp = self
            .client
            .get(format!("{}{path}", self.supabase_url))
            .headers(self.service_headers())
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
            .collect();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
    }

    async fn collect(resp: reqwest::Response) -> Result<UpstreamResponse, String> {
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
            .collect();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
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
        // Phase 2b seam: in production this reads `user_ctrader_tokens` and
        // mints/rotates a fresh access token (single-use grant chain). The
        // reqwest implementation currently surfaces "not connected" until
        // the WS broker work lands; tests inject a mock instead.
        let _ = user_id;
        Ok(None)
    }

    async fn ctrader_candles(&self, _req: &CtraderCandlesRequest) -> Result<Vec<Bar>, String> {
        Err("ctrader broker session is Phase 2b (not wired in this build)".to_string())
    }

    async fn ctrader_symbols(
        &self,
        _account_id: i64,
        _is_demo: bool,
    ) -> Result<Vec<Value>, String> {
        Err("ctrader broker session is Phase 2b (not wired in this build)".to_string())
    }

    async fn harvest_tick(&self) -> Result<HarvestOutcome, String> {
        // The broker session (ctraderHarvester) is Phase 2b. The HTTP
        // trigger (auth + overlap-guard response shape) is ported; the tick
        // itself is intentionally not executed by this build.
        Err("harvest broker session is Phase 2b (not wired in this build)".to_string())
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

/// Minimal percent-encoding for a single query value (user ids are UUIDs).
fn urlencoding_simple(value: &str) -> String {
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
