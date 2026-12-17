//! Upstream abstraction: **every** network call goes through [`Upstream`].
//!
//! The TypeScript handlers call the global `fetch` (or the Supabase JS SDK)
//! directly. The Rust port funnels all of it through one async trait so
//! route tests run against [`crate::mock::MockUpstream`] with zero network
//! access, and the binary wires [`ReqwestUpstream`].

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::apikeys::ApiKeyRow;
use crate::config::Config;
use crate::ctrader_broker::CtraderBroker;
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;

/// A proxied upstream response (status + headers + raw body bytes).
#[derive(Debug, Clone)]
pub struct UpstreamResponse {
    /// HTTP status code from the upstream.
    pub status: u16,
    /// `(name, value)` response headers.
    pub headers: Vec<(String, String)>,
    /// Raw body bytes (streaming upstreams are buffered; see report).
    pub body: Vec<u8>,
}

impl UpstreamResponse {
    /// Parse the body as JSON, `null` on failure (TS `.json().catch(() => null)`).
    #[must_use]
    pub fn json_or_null(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// `true` for 2xx statuses.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// A cTrader account reference as needed by the agent-candles handler seam.
#[derive(Debug, Clone)]
pub struct ConnectedAccount {
    /// Access token for the broker session.
    pub access_token: String,
    /// Default account id from the stored grant.
    pub default_account_id: i64,
    /// Whether the default account is demo.
    pub default_is_demo: bool,
}

/// Arguments for a broker trendbar fetch (Phase 2b WS seam).
#[derive(Debug, Clone)]
pub struct CtraderCandlesRequest {
    /// Access token for the account-authenticated broker session.
    pub access_token: String,
    /// Account to read from.
    pub account_id: i64,
    /// Broker symbol id.
    pub symbol_id: i64,
    /// Symbol name.
    pub symbol_name: String,
    /// Symbol digits (price scale).
    pub digits: i64,
    /// Canonical timeframe.
    pub timeframe: String,
    /// cTrader period enum value.
    pub period: i64,
    /// Number of bars requested.
    pub count: i64,
    /// Optional from-timestamp (ms).
    pub from_ms: Option<i64>,
    /// Optional to-timestamp (ms).
    pub to_ms: Option<i64>,
    /// Demo or live host selector.
    pub is_demo: bool,
}

/// One claimed harvest job row.
#[derive(Debug, Clone)]
pub struct HarvestJob {
    /// Queue row id.
    pub id: Value,
    /// Symbol name.
    pub symbol: String,
    /// Symbol id (broker).
    pub symbol_id: i64,
    /// Symbol digits.
    pub digits: i64,
    /// Timeframe string.
    pub timeframe: String,
    /// Attempt counter.
    pub attempts: i64,
}

/// Outcome of one bounded harvest tick (Phase 2b broker seam).
#[derive(Debug, Clone, Default)]
pub struct HarvestOutcome {
    /// Jobs successfully stored.
    pub processed: i64,
    /// Jobs still pending afterwards.
    pub remaining: i64,
    /// Per-job error strings.
    pub errors: Vec<String>,
    /// Whether the time budget stopped the batch early.
    pub time_capped: bool,
    /// Free-form note (overlap guard / empty queue).
    pub note: Option<String>,
}

/// Everything the handlers need from the outside world.
#[async_trait]
pub trait Upstream: Send + Sync {
    /// Verify a Supabase user access token → user id (`auth.getUser`).
    async fn supabase_get_user(&self, token: &str) -> Result<String, ()>;

    /// Supabase RPC `consume_proxy_rate_limit`.
    async fn rpc_consume_rate_limit(
        &self,
        key: &str,
        limit: i64,
        window_seconds: i64,
    ) -> Result<Option<RpcRateLimit>, ()>;

    /// `GET /rest/v1/api_keys?key_hash=eq.…&select=…` (full, then minimal select).
    async fn fetch_api_key_row(&self, key_hash: &str) -> Result<Option<ApiKeyRow>, ()>;

    /// Supabase RPC `consume_api_key_rate_limit` → allowed?
    async fn rpc_consume_api_key_rate_limit(&self, user_id: &str, key_id: &str)
        -> Result<bool, ()>;

    /// Fire-and-forget `last_used_at` touch (errors ignored by callers).
    async fn touch_api_key(&self, key_id: &str);

    /// Fire-and-forget audit row insert (errors ignored by callers).
    async fn audit_api_key_call(&self, row: &Value);

    /// Shared candle store series read (`candle_series` row).
    async fn fetch_candle_series(
        &self,
        symbol: &str,
        timeframe: &str,
    ) -> Result<Option<Value>, String>;

    /// ForexFactory CDN weekly calendar JSON.
    async fn fetch_ff_calendar(&self) -> Result<Vec<Value>, ()>;

    /// Generic GET proxy (Finnhub / FMP): full URL, returns status + JSON body.
    async fn get_proxy(&self, url: &str) -> Result<UpstreamResponse, String>;

    /// Generic POST proxy (NVIDIA / Zen): JSON body passthrough.
    async fn post_proxy(
        &self,
        url: &str,
        api_key: &str,
        body: &Value,
    ) -> Result<UpstreamResponse, String>;

    /// OpenAI audio transcription passthrough (raw request body + content type).
    async fn transcribe_proxy(
        &self,
        api_key: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<UpstreamResponse, String>;

    /// Load the caller's connected cTrader grant, including a resolved
    /// access token and default account (DB-stored, lease-guarded minting).
    async fn load_ctrader_connection(
        &self,
        user_id: &str,
    ) -> Result<Option<ConnectedAccount>, String>;

    /// Broker trendbar fetch for the agent-candles route (real WS session).
    async fn ctrader_candles(&self, req: &CtraderCandlesRequest) -> Result<Vec<Bar>, String>;

    /// Symbols on the account for agent-candles resolution (real WS session).
    async fn ctrader_symbols(
        &self,
        account_id: i64,
        is_demo: bool,
        access_token: &str,
    ) -> Result<Vec<Value>, String>;

    /// One bounded harvest tick: overlap guard → claim → fetch → store.
    async fn harvest_tick(&self) -> Result<HarvestOutcome, String>;

    /// Context-aware harvest tick used by the HTTP handler. Mocks keep the
    /// configured outcome via the default `harvest_tick`; production runs the
    /// real service-session orchestrator against the broker and REST store.
    async fn harvest_tick_with(
        &self,
        _config: &Config,
        _broker: &dyn CtraderBroker,
    ) -> Result<HarvestOutcome, String> {
        self.harvest_tick().await
    }

    /// Whether any queue row was claimed in the last `minutes` (overlap guard).
    async fn harvest_recent_claims(&self, _minutes: i64) -> Result<bool, String> {
        Ok(false)
    }

    /// Seed missing queue rows from the broker symbol list (idempotent).
    async fn harvest_seed_queue(&self, _rows: &[Value]) -> Result<(), String> {
        Ok(())
    }

    /// Atomically claim up to `limit` harvest jobs.
    async fn harvest_claim_jobs(&self, _limit: i64) -> Result<Vec<HarvestJob>, String> {
        Ok(Vec::new())
    }

    /// Mark a claimed job `done`, `error` or `pending`.
    async fn harvest_mark_job(&self, _id: &Value, _status: &str) -> Result<(), String> {
        Ok(())
    }

    /// Count pending harvest jobs after a tick.
    async fn harvest_remaining(&self) -> Result<i64, String> {
        Ok(0)
    }

    /// Upsert one `candle_series` row.
    async fn harvest_upsert_candle_series(&self, _row: &Value) -> Result<(), String> {
        Ok(())
    }

    /// Logout cleanup: delete the user's stored cTrader token row.
    async fn delete_ctrader_token(&self, user_id: &str);

    // ---- Phase 2b cTrader grant-chain store (defaults fail safe/open like
    // the TS helpers; `ReqwestUpstream` overrides with real REST calls and
    // `MockUpstream` with recorded fixtures). ----

    /// `user_ctrader_tokens` row for the user (full select), if any.
    async fn ctrader_token_row(&self, _user_id: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// Legacy per-user refresh token (`service_config.ctrader_refresh_<id>`).
    async fn legacy_refresh_token(&self, _user_id: &str) -> Result<String, String> {
        Ok(String::new())
    }

    /// Refresh-token lease RPC (`try_/release_ctrader_token_refresh_lock`).
    /// Acquire returns whether the lease was granted; release always `true`.
    async fn set_refresh_lease(&self, _user_id: &str, _acquire: bool) -> Result<bool, String> {
        Err("ctrader_refresh_lock_unavailable".to_string())
    }

    /// Persist a rotated token pair (upsert first, PATCH fallback — the
    /// production impl surfaces HTTP status/body on failure, never swallows).
    async fn persist_rotated_token(&self, _args: &PersistTokenArgs) -> Result<(), String> {
        Err("persist not implemented by this upstream".to_string())
    }

    /// All portfolio rows for the user (full select, minimal fallback).
    async fn portfolio_rows(&self, _user_id: &str) -> Result<Option<Vec<Value>>, String> {
        Ok(None)
    }

    /// Strict locks read: `Err` = unreachable (distinct from "no locks").
    async fn portfolio_locks_strict(
        &self,
        _user_id: &str,
        _portfolio_id: &str,
    ) -> Result<Option<Value>, String> {
        Err("portfolio locks unavailable".to_string())
    }

    /// User timezone from `profiles` (fallback `Africa/Johannesburg`).
    async fn user_timezone(&self, _user_id: &str) -> Result<String, String> {
        Ok("Africa/Johannesburg".to_string())
    }

    /// Completed idempotency row for a key, if any (fail-open `None`).
    async fn lookup_idempotency(&self, _key: &str) -> Option<Value> {
        None
    }

    /// Store a completed idempotency result (best-effort).
    async fn store_idempotency(&self, _args: &IdempotencyStoreArgs) {}

    /// Record a lock-block telemetry row (best-effort, 2.5s bound in prod).
    async fn record_lock_block(&self, _user_id: &str, _portfolio_id: &str, _rule: &str) {}

    /// Fire-and-forget agent provenance mark (`agent_trade_marks`).
    async fn record_agent_mark(&self, _row: &Value) {}

    /// `service_config` value read (harvester rotated-token store).
    async fn service_config_get(&self, _key: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// `service_config` value upsert (harvester rotated-token store).
    async fn service_config_set(&self, _key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Arguments for persisting a rotated cTrader token pair.
#[derive(Debug, Clone)]
pub struct PersistTokenArgs {
    /// Owning user id.
    pub user_id: String,
    /// New (rotated) refresh token.
    pub new_refresh_token: String,
    /// Previous refresh token (ignored by the store; kept for parity/logging).
    pub previous_token: Option<String>,
    /// New access token, when minting.
    pub new_access_token: Option<String>,
    /// Access-token expiry (ISO-8601), when minting.
    pub access_token_expires_at: Option<String>,
}

/// Arguments for storing a completed idempotent order.
#[derive(Debug, Clone)]
pub struct IdempotencyStoreArgs {
    /// Idempotency key.
    pub key: String,
    /// Owning user id.
    pub user_id: String,
    /// Broker account id.
    pub account_id: i64,
    /// Order-params hash.
    pub params_hash: String,
    /// Stored result body (replayed verbatim on duplicate).
    pub result: Value,
}

/// Shared handle used in `AppState`.
pub type SharedUpstream = Arc<dyn Upstream>;

pub use crate::reqwest_upstream::ReqwestUpstream;
