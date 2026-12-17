//! `MockConfig` knobs for `MockUpstream` (split from `mock`).

use serde_json::{json, Value};

use crate::apikeys::ApiKeyRow;
use crate::harvest::Bar;
use crate::ratelimit::RpcRateLimit;
use crate::upstream::{ConnectedAccount, HarvestJob, HarvestOutcome, UpstreamResponse};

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
    /// Error returned by `ctrader_candles` (broker ERROR_RES path).
    pub ctrader_candles_error: Option<String>,
    /// Harvest tick outcome.
    pub harvest_outcome: HarvestOutcome,
    /// Error message for `harvest_tick`.
    pub harvest_error: Option<String>,
    /// Overlap guard reports a recent claim (no service session minted).
    pub harvest_recent_claims: bool,
    /// Claimable harvest jobs consumed by `harvest_claim_jobs`.
    pub harvest_jobs: Vec<HarvestJob>,
    /// Pending count returned by `harvest_remaining`.
    pub harvest_remaining: i64,
    /// Stored `user_ctrader_tokens` row (Phase 2b).
    pub ctrader_token_row: Option<Value>,
    /// Error for `ctrader_token_row`.
    pub ctrader_token_error: Option<String>,
    /// Legacy `service_config` refresh token.
    pub legacy_refresh: String,
    /// Whether the refresh lease is granted.
    pub lease_granted: bool,
    /// Error for `persist_rotated_token`.
    pub persist_error: Option<String>,
    /// Portfolio rows (`None` = unavailable/fail-open).
    pub portfolio_rows: Option<Vec<Value>>,
    /// Locks JSON by portfolio id.
    pub locks_by_portfolio: std::collections::BTreeMap<String, Option<Value>>,
    /// Strict locks read fails (unreachable table).
    pub locks_error: bool,
    /// User timezone.
    pub user_timezone: String,
    /// Stored idempotency row for lookups.
    pub idempotency_row: Option<Value>,
    /// `service_config` map (harvester token store).
    pub service_config: std::collections::BTreeMap<String, String>,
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
            ctrader_candles_error: None,
            harvest_outcome: HarvestOutcome {
                processed: 3,
                remaining: 40,
                errors: Vec::new(),
                time_capped: false,
                note: None,
            },
            harvest_error: None,
            harvest_recent_claims: false,
            harvest_jobs: Vec::new(),
            harvest_remaining: 0,
            ctrader_token_row: Some(json!({
                "access_token": "tok",
                "access_token_expires_at": "2999-01-01T00:00:00Z",
                "refresh_token": "refresh-1",
                "default_account_id": 42,
                "is_demo": true,
            })),
            ctrader_token_error: None,
            legacy_refresh: String::new(),
            lease_granted: true,
            persist_error: None,
            portfolio_rows: Some(vec![json!({
                "id": "pf-1", "name": "Main", "is_default": true, "is_archived": false,
                "created_at": "2024-01-01T00:00:00Z",
                "accounts": [{ "provider": "ctrader", "externalAccountId": "42" }]
            })]),
            locks_by_portfolio: std::collections::BTreeMap::new(),
            locks_error: false,
            user_timezone: "Africa/Johannesburg".to_string(),
            idempotency_row: None,
            service_config: std::collections::BTreeMap::new(),
        }
    }
}
