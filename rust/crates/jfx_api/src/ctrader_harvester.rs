//! Service-account harvester session (`api/_lib/ctraderHarvester.ts`).
//!
//! Authenticates a dedicated SERVICE account server-side (separate from any
//! end-user grant) and pulls trendbar history. The rotated refresh token is
//! persisted to `service_config.ctrader_service_refresh_token` — cTrader
//! rotates it on every mint, so failing to save it breaks the next run with
//! `ACCESS_DENIED`. Pure trendbar helpers live in [`crate::harvest`]
//! (Phase 2a port of `harvestCore.js`); this module is the network layer,
//! behind the [`CtraderBroker`] trait (mocked in tests).

use serde_json::Value;

use crate::config::Config;
use crate::ctrader::js_number;
use crate::ctrader_broker::{CtraderBroker, SessionOpen, SharedSession};
use crate::harvest::{decode_trendbars, Bar};
use crate::upstream::{HarvestJob, HarvestOutcome, Upstream};

pub use crate::harvest::{cap_to_newest, merge_bars, normalize_symbol, CTRADER_PRICE_SCALE};

/// `service_config` key holding the rotated harvester refresh token.
pub const SERVICE_REFRESH_KEY: &str = "ctrader_service_refresh_token";

/// Timeframe string → ProtoOATrendbarPeriod enum (host/demo unaffected).
#[must_use]
pub fn map_timeframe_to_ctrader_period(timeframe: &str) -> i64 {
    match timeframe.trim().to_uppercase().as_str() {
        "M1" | "1M" => 1,
        "M2" | "2M" => 2,
        "M3" | "3M" => 3,
        "M4" | "4M" => 4,
        "M5" | "5M" => 5,
        "M10" | "10M" => 6,
        "M15" | "15M" => 7,
        "M30" | "30M" => 8,
        "H1" | "1H" => 9,
        "H4" | "4H" => 10,
        "D1" | "1D" => 11,
        "W1" | "1W" => 12,
        "MN1" | "MN" => 13,
        _ => 9,
    }
}

/// Authenticated harvester service session parameters.
#[derive(Debug, Clone)]
pub struct ServiceSession {
    /// Minted access token.
    pub access_token: String,
    /// Service trader account id.
    pub ctid_trader_account_id: i64,
    /// Demo or live host.
    pub is_demo: bool,
    /// OAuth client id.
    pub client_id: String,
    /// OAuth client secret.
    pub client_secret: String,
}

/// Mint a short-lived access token from the service refresh token.
/// The harvester grant answers snake_case; both casings are accepted here
/// (TS `mintAccessToken` reads snake_case only — documented, harmless).
pub async fn mint_service_access_token<B: CtraderBroker + ?Sized>(
    broker: &B,
    config: &Config,
    refresh_token: &str,
) -> Result<(String, Option<String>, i64), String> {
    if config.ctrader_client_id.is_empty() || config.ctrader_client_secret.is_empty() {
        return Err("cTrader app credentials not configured".to_string());
    }
    let resp = broker
        .refresh_grant(
            refresh_token,
            &config.ctrader_client_id,
            &config.ctrader_client_secret,
        )
        .await?;
    let body = &resp.body;
    let access = body
        .get("access_token")
        .or_else(|| body.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !(200..300).contains(&resp.status) || access.is_empty() {
        let message = ["error", "description", "error_description"]
            .iter()
            .find_map(|k| body.get(*k).and_then(Value::as_str))
            .map_or_else(
                || format!("Token refresh failed ({})", resp.status),
                ToString::to_string,
            );
        return Err(message);
    }
    let rotated = body
        .get("refresh_token")
        .or_else(|| body.get("refreshToken"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let expires_in = body
        .get("expires_in")
        .or_else(|| body.get("expiresIn"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .map_or(2_628_000, |v| v as i64);
    Ok((access, rotated, expires_in))
}

/// Build a fully-authenticated service session: rotated token from
/// `service_config` (env is only the bootstrap fallback), mint, persist the
/// rotation, then open the broker WS session.
pub async fn create_service_session<U: Upstream + ?Sized, B: CtraderBroker + ?Sized>(
    upstream: &U,
    broker: &B,
    config: &Config,
) -> Result<(ServiceSession, SharedSession), String> {
    let account_id: i64 = config
        .ctrader_service_account_id
        .trim()
        .parse()
        .unwrap_or(0);
    if account_id == 0 {
        return Err(
            "Service cTrader session not configured (CTRADER_SERVICE_ACCOUNT_ID)".to_string(),
        );
    }
    let is_demo = config.ctrader_service_is_demo.trim() != "false";
    let mut refresh_token = config.ctrader_service_refresh_token.clone();
    if let Ok(Some(saved)) = upstream.service_config_get(SERVICE_REFRESH_KEY).await {
        if !saved.is_empty() {
            refresh_token = saved;
        }
    }
    if refresh_token.is_empty() {
        return Err("Service cTrader session not configured (CTRADER_SERVICE_REFRESH_TOKEN missing and no rotated token in service_config)".to_string());
    }
    let (access_token, rotated, _expires) =
        mint_service_access_token(broker, config, &refresh_token).await?;
    if let Some(rotated) = &rotated {
        // Best-effort in TS (logged, not fatal) — but a lost rotation breaks
        // the *next* run; surface nothing here yet never skip the attempt.
        let _ = upstream
            .service_config_set(SERVICE_REFRESH_KEY, rotated)
            .await;
    }
    let session = ServiceSession {
        access_token: access_token.clone(),
        ctid_trader_account_id: account_id,
        is_demo,
        client_id: config.ctrader_client_id.clone(),
        client_secret: config.ctrader_client_secret.clone(),
    };
    let ws = broker
        .open_session(&SessionOpen {
            is_demo,
            account_id: Some(account_id),
            access_token,
            client_id: session.client_id.clone(),
            client_secret: session.client_secret.clone(),
        })
        .await?;
    Ok((session, ws))
}

/// One harvest target symbol.
#[derive(Debug, Clone)]
pub struct HarvestTarget {
    /// Broker symbol name.
    pub symbol_name: String,
    /// Broker symbol id.
    pub symbol_id: i64,
    /// Price digits.
    pub digits: i64,
}

/// List all tradeable symbols visible to the service account (2114).
pub async fn list_symbols(
    session: &dyn crate::ctrader_broker::BrokerSession,
    info: &ServiceSession,
) -> Result<Vec<HarvestTarget>, String> {
    let data = session
        .send(
            crate::ctrader::pt::SYMBOLS_LIST_REQ,
            serde_json::json!({ "ctidTraderAccountId": info.ctid_trader_account_id }),
        )
        .await?;
    let list = data
        .get("symbol")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(list
        .iter()
        .filter_map(|s| {
            let name = ["symbolName", "name"]
                .iter()
                .find_map(|k| s.get(*k).and_then(Value::as_str))
                .unwrap_or_default()
                .to_string();
            let symbol_id = js_number(s.get("symbolId")) as i64;
            if name.is_empty() || symbol_id <= 0 {
                return None;
            }
            let digits_raw = js_number(s.get("digits"));
            Some(HarvestTarget {
                symbol_name: name,
                symbol_id,
                digits: if digits_raw.is_finite() {
                    digits_raw as i64
                } else {
                    5
                },
            })
        })
        .collect())
}

/// Fetch recent trendbars for one symbol/timeframe (2137).
pub async fn fetch_trendbars(
    session: &dyn crate::ctrader_broker::BrokerSession,
    info: &ServiceSession,
    target: &HarvestTarget,
    timeframe: &str,
    from_timestamp: Option<i64>,
    to_timestamp: Option<i64>,
    count: Option<i64>,
) -> Result<Vec<Bar>, String> {
    let mut payload = serde_json::json!({
        "ctidTraderAccountId": info.ctid_trader_account_id,
        "symbolId": target.symbol_id,
        "period": map_timeframe_to_ctrader_period(timeframe),
    });
    if let Some(from) = from_timestamp {
        payload["fromTimestamp"] = serde_json::json!(from);
    }
    if let Some(to) = to_timestamp {
        payload["toTimestamp"] = serde_json::json!(to);
    }
    if let Some(n) = count {
        payload["count"] = serde_json::json!(n);
    }
    let res = session
        .send(crate::ctrader::pt::GET_TRENDBARS_REQ, payload)
        .await?;
    let bars = res
        .get("trendbar")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(decode_trendbars(&bars, target.digits as i32))
}

const DEFAULT_HARVEST_TIMEFRAMES: &[&str] = &["M1", "M5", "M15", "M30", "H1", "H4", "D1"];
const DEFAULT_HARVEST_BATCH_SIZE: i64 = 15;
const MAX_HARVEST_BATCH_SIZE: i64 = 50;
const MAX_HARVEST_SERIES_BARS: usize = 2000;
const HARVEST_TIME_BUDGET: std::time::Duration = std::time::Duration::from_secs(45);
const HARVEST_OVERLAP_MINUTES: i64 = 14;

fn harvest_timeframes(config: &Config) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in config.harvest_timeframes.split(',') {
        let tf = raw.trim().to_uppercase();
        if tf.is_empty() || out.iter().any(|existing| existing == &tf) {
            continue;
        }
        out.push(tf);
    }
    if out.is_empty() {
        out = DEFAULT_HARVEST_TIMEFRAMES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }
    out
}

fn harvest_batch_size(config: &Config) -> i64 {
    config
        .harvest_batch_size
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_HARVEST_BATCH_SIZE)
        .clamp(1, MAX_HARVEST_BATCH_SIZE)
}

async fn harvest_one_job<U: Upstream + ?Sized>(
    upstream: &U,
    session: &dyn crate::ctrader_broker::BrokerSession,
    info: &ServiceSession,
    job: &HarvestJob,
) -> Result<(), String> {
    let target = HarvestTarget {
        symbol_name: job.symbol.clone(),
        symbol_id: job.symbol_id,
        digits: job.digits,
    };
    let incoming = fetch_trendbars(
        session,
        info,
        &target,
        &job.timeframe,
        None,
        None,
        Some((MAX_HARVEST_SERIES_BARS + 100) as i64),
    )
    .await?;
    if incoming.is_empty() {
        return Err("no bars returned".to_string());
    }
    let existing_row = upstream
        .fetch_candle_series(&job.symbol, &job.timeframe)
        .await?;
    let existing: Vec<Bar> = existing_row
        .as_ref()
        .and_then(|row| row.get("bars"))
        .and_then(Value::as_array)
        .map(|bars| bars.iter().filter_map(Bar::from_json).collect())
        .unwrap_or_default();
    let merged = cap_to_newest(merge_bars(&existing, &incoming), MAX_HARVEST_SERIES_BARS);
    let last_bar_time = merged.last().map_or(0, |bar| bar.time);
    let bars_json = serde_json::to_value(&merged).map_err(|e| e.to_string())?;
    let row = serde_json::json!({
        "symbol": job.symbol,
        "timeframe": job.timeframe,
        "bars": bars_json,
        "bar_count": merged.len(),
        "last_bar_time": last_bar_time,
        "digits": job.digits,
        "updated_at": chrono::Utc::now().to_rfc3339(),
    });
    upstream.harvest_upsert_candle_series(&row).await
}

async fn run_harvest_session<U: Upstream + ?Sized>(
    upstream: &U,
    session: &dyn crate::ctrader_broker::BrokerSession,
    info: &ServiceSession,
    config: &Config,
) -> Result<HarvestOutcome, String> {
    let timeframes = harvest_timeframes(config);
    let batch_size = harvest_batch_size(config);
    let mut jobs = upstream.harvest_claim_jobs(batch_size).await?;
    if jobs.is_empty() {
        let symbols = list_symbols(session, info).await?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut rows: Vec<Value> = Vec::new();
        for target in &symbols {
            for timeframe in &timeframes {
                rows.push(serde_json::json!({
                    "symbol": target.symbol_name,
                    "symbol_id": target.symbol_id,
                    "digits": target.digits,
                    "timeframe": timeframe,
                    "status": "pending",
                    "attempts": 0,
                    "updated_at": now,
                }));
            }
        }
        upstream.harvest_seed_queue(&rows).await?;
        jobs = upstream.harvest_claim_jobs(batch_size).await?;
        if jobs.is_empty() {
            let remaining = upstream.harvest_remaining().await.unwrap_or(0);
            return Ok(HarvestOutcome {
                processed: 0,
                remaining,
                errors: Vec::new(),
                time_capped: false,
                note: Some(if symbols.is_empty() {
                    "harvest queue empty: no broker symbols".to_string()
                } else {
                    "harvest queue empty after seeding".to_string()
                }),
            });
        }
    }

    let mut outcome = HarvestOutcome::default();
    let started = std::time::Instant::now();
    let mut idx = 0usize;
    while idx < jobs.len() {
        if started.elapsed() >= HARVEST_TIME_BUDGET {
            outcome.time_capped = true;
            for leftover in &jobs[idx..] {
                let _ = upstream.harvest_mark_job(&leftover.id, "pending").await;
            }
            break;
        }
        let job = &jobs[idx];
        idx += 1;
        match harvest_one_job(upstream, session, info, job).await {
            Ok(()) => match upstream.harvest_mark_job(&job.id, "done").await {
                Ok(()) => outcome.processed += 1,
                Err(message) => {
                    outcome
                        .errors
                        .push(format!("{}/{}: {message}", job.symbol, job.timeframe));
                    break;
                }
            },
            Err(message) => {
                outcome
                    .errors
                    .push(format!("{}/{}: {message}", job.symbol, job.timeframe));
                let _ = upstream.harvest_mark_job(&job.id, "error").await;
                break;
            }
        }
    }
    outcome.remaining = upstream.harvest_remaining().await.unwrap_or(0);
    Ok(outcome)
}

/// Execute one bounded harvest tick: overlap guard → service session →
/// claim/seed → fetch/merge/store → summary. The service session token is
/// minted only after the overlap guard passes; rotated refresh tokens are
/// persisted by [`create_service_session`].
pub async fn run_harvest_tick<U: Upstream + ?Sized, B: CtraderBroker + ?Sized>(
    upstream: &U,
    broker: &B,
    config: &Config,
) -> Result<HarvestOutcome, String> {
    if upstream
        .harvest_recent_claims(HARVEST_OVERLAP_MINUTES)
        .await?
    {
        return Ok(HarvestOutcome {
            processed: 0,
            remaining: upstream.harvest_remaining().await.unwrap_or(0),
            errors: Vec::new(),
            time_capped: false,
            note: Some(
                "overlap guard: another harvest tick claimed jobs in the last 14 minutes"
                    .to_string(),
            ),
        });
    }
    let (info, session) = create_service_session(upstream, broker, config).await?;
    let result = run_harvest_session(upstream, session.as_ref(), &info, config).await;
    session.close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockConfig, MockUpstream};
    use crate::mock_broker::{MockBrokerConfig, MockCtraderBroker};

    #[tokio::test]
    async fn service_session_mints_persists_rotation_and_opens() {
        let mut mock = MockConfig::default();
        mock.service_config
            .insert(SERVICE_REFRESH_KEY.to_string(), "saved-refresh".to_string());
        let upstream = MockUpstream::with_config(mock);
        let broker = MockCtraderBroker::with_config(MockBrokerConfig::default());
        let config = Config {
            ctrader_client_id: "cid".to_string(),
            ctrader_client_secret: "secret".to_string(),
            ctrader_service_account_id: "4242".to_string(),
            ctrader_service_refresh_token: "env-bootstrap".to_string(),
            ..Config::default()
        };
        let (info, _ws) = create_service_session(&upstream, &broker, &config)
            .await
            .expect("service session builds against mocks");
        assert_eq!(info.ctid_trader_account_id, 4242);
        assert_eq!(info.access_token, "refreshed-access");
        assert!(info.is_demo);
        // Rotated token persisted back to service_config.
        let saved = upstream
            .service_config_get(SERVICE_REFRESH_KEY)
            .await
            .expect("config read");
        assert_eq!(saved.as_deref(), Some("refreshed-refresh"));
    }

    fn harvest_config() -> Config {
        Config {
            ctrader_client_id: "cid".to_string(),
            ctrader_client_secret: "secret".to_string(),
            ctrader_service_account_id: "4242".to_string(),
            ctrader_service_refresh_token: "env-refresh".to_string(),
            harvest_batch_size: "5".to_string(),
            ..Config::default()
        }
    }

    #[tokio::test]
    async fn harvest_tick_fetches_merges_and_stores_series() {
        let mock = MockConfig {
            candle_series: None,
            harvest_jobs: vec![HarvestJob {
                id: serde_json::json!(1),
                symbol: "EURUSD".to_string(),
                symbol_id: 1,
                digits: 5,
                timeframe: "H1".to_string(),
                attempts: 0,
            }],
            harvest_remaining: 4,
            ..MockConfig::default()
        };
        let upstream = MockUpstream::with_config(mock);
        let broker_cfg = MockBrokerConfig {
            trendbars: serde_json::json!({
                "trendbar": [{
                    "low": 108500,
                    "deltaOpen": 0,
                    "deltaHigh": 25,
                    "deltaClose": 20,
                    "utcTimestampInMinutes": 28400000
                }]
            }),
            ..MockBrokerConfig::default()
        };
        let broker = MockCtraderBroker::with_config(broker_cfg);
        let outcome = run_harvest_tick(&upstream, &broker, &harvest_config())
            .await
            .expect("harvest tick");
        assert_eq!(outcome.processed, 1);
        assert_eq!(outcome.remaining, 4);
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert!(!outcome.time_capped);
        let saved = upstream
            .service_config_get(SERVICE_REFRESH_KEY)
            .await
            .expect("service config");
        assert_eq!(saved.as_deref(), Some("refreshed-refresh"));
        let upserts = upstream.harvest_series_upserted.lock().unwrap();
        assert_eq!(upserts.len(), 1);
        let row = &upserts[0];
        assert_eq!(row["symbol"], "EURUSD");
        assert_eq!(row["timeframe"], "H1");
        assert_eq!(row["bar_count"], 1);
        assert_eq!(row["digits"], 5);
        let close = row["bars"][0]["close"].as_f64().unwrap_or_default();
        assert!((close - 1.0852).abs() < 1e-9, "{row}");
        let statuses = upstream.harvest_status_updates.lock().unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].1, "done");
    }

    #[tokio::test]
    async fn harvest_tick_overlap_guard_skips_mint() {
        let mock = MockConfig {
            harvest_recent_claims: true,
            harvest_remaining: 7,
            ..MockConfig::default()
        };
        let upstream = MockUpstream::with_config(mock);
        let broker = MockCtraderBroker::with_config(MockBrokerConfig::default());
        let outcome = run_harvest_tick(&upstream, &broker, &harvest_config())
            .await
            .expect("overlap guard");
        assert_eq!(outcome.processed, 0);
        assert_eq!(outcome.remaining, 7);
        assert!(outcome
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("overlap guard"));
        assert_eq!(*broker.opens.lock().unwrap(), 0, "no broker session/mint");
    }

    #[test]
    fn timeframe_periods_match_proto_types() {
        assert_eq!(map_timeframe_to_ctrader_period("M1"), 1);
        assert_eq!(map_timeframe_to_ctrader_period("15m"), 7);
        assert_eq!(map_timeframe_to_ctrader_period("H1"), 9);
        assert_eq!(map_timeframe_to_ctrader_period("1D"), 11);
        assert_eq!(map_timeframe_to_ctrader_period("bogus"), 9);
    }
}
