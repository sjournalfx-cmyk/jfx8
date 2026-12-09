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
use crate::upstream::Upstream;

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

    #[test]
    fn timeframe_periods_match_proto_types() {
        assert_eq!(map_timeframe_to_ctrader_period("M1"), 1);
        assert_eq!(map_timeframe_to_ctrader_period("15m"), 7);
        assert_eq!(map_timeframe_to_ctrader_period("H1"), 9);
        assert_eq!(map_timeframe_to_ctrader_period("1D"), 11);
        assert_eq!(map_timeframe_to_ctrader_period("bogus"), 9);
    }
}
