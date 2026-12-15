//! Live per-user cTrader reads (`load_ctrader_connection`, symbols, candles).
//!
//! Reuses the same broker/WS building blocks as the harvester: resolve the
//! user's grant with the lease-guarded [`load_user_ctrader_access_token`],
//! open an account-authenticated session, list symbols (2114) and fetch
//! trendbars (2137). Trendbar prices are decoded with the fixed 1/100000
//! scale in [`crate::harvest::decode_trendbars`] and only then rounded to
//! the symbol's `digits` (so USDJPY raw `16180500` → `161.805`, not `16180.5`).
//!
//! All functions are generic over [`Upstream`]/[`CtraderBroker`] so tests
//! run against `MockUpstream` + `MockCtraderBroker` and never touch a real
//! account.

use serde_json::{json, Value};

use crate::ctrader::{js_number, pt};
use crate::ctrader_broker::{CtraderBroker, SessionOpen, SharedSession};
use crate::ctrader_harvester::{fetch_trendbars, list_symbols, HarvestTarget, ServiceSession};
use crate::ctrader_token::load_user_ctrader_access_token;
use crate::harvest::Bar;
use crate::upstream::{ConnectedAccount, CtraderCandlesRequest, Upstream};

/// Resolve the caller's stored grant + access token (minting under the
/// refresh lease when the cached token has expired). When the stored default
/// account id is missing, ask the broker for the account list and pick a
/// same-host account.
pub async fn load_connection<U: Upstream + ?Sized, B: CtraderBroker + ?Sized>(
    upstream: &U,
    broker: &B,
    client_id: &str,
    client_secret: &str,
    user_id: &str,
) -> Result<Option<ConnectedAccount>, String> {
    if client_id.is_empty() || client_secret.is_empty() {
        return Err("cTrader OAuth credentials are not configured".to_string());
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let Some(access) = load_user_ctrader_access_token(
        upstream,
        broker,
        client_id,
        client_secret,
        user_id,
        false,
        now_ms,
    )
    .await?
    else {
        return Ok(None);
    };

    let mut account_id = access.default_account_id.unwrap_or(0);
    let mut is_demo = access.default_is_demo;
    if account_id <= 0 {
        let Some((resolved_id, resolved_demo)) = pick_account(
            broker,
            client_id,
            client_secret,
            &access.access_token,
            is_demo,
        )
        .await?
        else {
            return Err("No cTrader accounts found for this user".to_string());
        };
        account_id = resolved_id;
        is_demo = resolved_demo;
    }
    Ok(Some(ConnectedAccount {
        access_token: access.access_token,
        default_account_id: account_id,
        default_is_demo: is_demo,
    }))
}

async fn accounts_for_host<B: CtraderBroker + ?Sized>(
    broker: &B,
    client_id: &str,
    client_secret: &str,
    access_token: &str,
    is_demo: bool,
) -> Result<Vec<Value>, String> {
    let session = broker
        .open_session(&SessionOpen {
            is_demo,
            account_id: None,
            access_token: access_token.to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
        })
        .await?;
    let result = session
        .send(
            pt::GET_ACCOUNTS_BY_TOKEN_REQ,
            json!({ "accessToken": access_token }),
        )
        .await;
    session.close();
    let payload = result?;
    Ok(payload
        .get("ctidTraderAccount")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

async fn pick_account<B: CtraderBroker + ?Sized>(
    broker: &B,
    client_id: &str,
    client_secret: &str,
    access_token: &str,
    preferred_is_demo: bool,
) -> Result<Option<(i64, bool)>, String> {
    let mut errors: Vec<String> = Vec::new();
    for is_demo in [preferred_is_demo, !preferred_is_demo] {
        match accounts_for_host(broker, client_id, client_secret, access_token, is_demo).await {
            Ok(accounts) => {
                let chosen = accounts
                    .iter()
                    .find(|a| a.get("isLive").and_then(Value::as_bool) == Some(!is_demo))
                    .or_else(|| accounts.first());
                if let Some(account) = chosen {
                    let id = js_number(account.get("ctidTraderAccountId")) as i64;
                    if id > 0 {
                        let demo = account.get("isLive").and_then(Value::as_bool) != Some(true);
                        return Ok(Some((id, demo)));
                    }
                }
            }
            Err(message) => errors.push(format!("{is_demo}: {message}")),
        }
    }
    if errors.len() >= 2 {
        return Err(format!(
            "cTrader account lookup failed ({})",
            errors.join("; ")
        ));
    }
    Ok(None)
}

fn service_session(
    client_id: &str,
    client_secret: &str,
    access_token: &str,
    account_id: i64,
    is_demo: bool,
) -> ServiceSession {
    ServiceSession {
        access_token: access_token.to_string(),
        ctid_trader_account_id: account_id,
        is_demo,
        client_id: client_id.to_string(),
        client_secret: client_secret.to_string(),
    }
}

async fn open_account_session<B: CtraderBroker + ?Sized>(
    broker: &B,
    client_id: &str,
    client_secret: &str,
    access_token: &str,
    account_id: i64,
    is_demo: bool,
) -> Result<SharedSession, String> {
    broker
        .open_session(&SessionOpen {
            is_demo,
            account_id: Some(account_id),
            access_token: access_token.to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
        })
        .await
}

/// List broker symbols for an account as `{symbolId, symbolName, digits}`.
pub async fn symbols<B: CtraderBroker + ?Sized>(
    broker: &B,
    client_id: &str,
    client_secret: &str,
    account_id: i64,
    is_demo: bool,
    access_token: &str,
) -> Result<Vec<Value>, String> {
    if access_token.is_empty() {
        return Err("cTrader access token is missing".to_string());
    }
    let (account_id, is_demo) = if account_id > 0 {
        (account_id, is_demo)
    } else {
        match pick_account(broker, client_id, client_secret, access_token, is_demo).await? {
            Some(pair) => pair,
            None => return Err("No cTrader accounts found for this user".to_string()),
        }
    };
    let info = service_session(client_id, client_secret, access_token, account_id, is_demo);
    let session = open_account_session(
        broker,
        client_id,
        client_secret,
        access_token,
        account_id,
        is_demo,
    )
    .await?;
    let result = list_symbols(session.as_ref(), &info).await;
    session.close();
    let targets = result?;
    Ok(targets
        .into_iter()
        .map(|t| {
            json!({
                "symbolId": t.symbol_id,
                "symbolName": t.symbol_name,
                "digits": t.digits,
            })
        })
        .collect())
}

/// Fetch trendbars for one resolved symbol/timeframe window.
pub async fn candles<B: CtraderBroker + ?Sized>(
    broker: &B,
    client_id: &str,
    client_secret: &str,
    req: &CtraderCandlesRequest,
) -> Result<Vec<Bar>, String> {
    if req.access_token.is_empty() {
        return Err("cTrader access token is missing".to_string());
    }
    if req.account_id <= 0 {
        return Err("No cTrader accounts found for this user".to_string());
    }
    let info = service_session(
        client_id,
        client_secret,
        &req.access_token,
        req.account_id,
        req.is_demo,
    );
    let target = HarvestTarget {
        symbol_name: req.symbol_name.clone(),
        symbol_id: req.symbol_id,
        digits: req.digits,
    };
    let session = open_account_session(
        broker,
        client_id,
        client_secret,
        &req.access_token,
        req.account_id,
        req.is_demo,
    )
    .await?;
    let result = fetch_trendbars(
        session.as_ref(),
        &info,
        &target,
        &req.timeframe,
        req.from_ms,
        req.to_ms,
        Some(req.count),
    )
    .await;
    session.close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockConfig, MockUpstream};
    use crate::mock_broker::{MockBrokerConfig, MockCtraderBroker};

    fn request(symbol: &str, symbol_id: i64, digits: i64) -> CtraderCandlesRequest {
        CtraderCandlesRequest {
            access_token: "tok".to_string(),
            account_id: 42,
            symbol_id,
            symbol_name: symbol.to_string(),
            digits,
            timeframe: "H1".to_string(),
            period: 9,
            count: 500,
            from_ms: None,
            to_ms: None,
            is_demo: true,
        }
    }

    fn broker_with_bar(low: i64, delta_close: i64) -> MockCtraderBroker {
        MockCtraderBroker::with_config(MockBrokerConfig {
            trendbars: json!({
                "trendbar": [{
                    "low": low,
                    "deltaOpen": 0,
                    "deltaHigh": 5,
                    "deltaClose": delta_close,
                    "utcTimestampInMinutes": 28400000
                }]
            }),
            ..MockBrokerConfig::default()
        })
    }

    #[tokio::test]
    async fn usdjpy_digits3_decodes_fixed_scale_to_161_805() {
        let broker = broker_with_bar(16_180_500, 0);
        let bars = candles(&broker, "cid", "secret", &request("USDJPY", 3, 3))
            .await
            .expect("candles");
        assert_eq!(bars.len(), 1);
        assert!((bars[0].close - 161.805).abs() < 1e-9, "{}", bars[0].close);
        assert!((bars[0].low - 161.805).abs() < 1e-9, "{}", bars[0].low);
    }

    #[tokio::test]
    async fn eurusd_digits5_decodes_raw_107616_to_1_07616() {
        let broker = broker_with_bar(107_616, 0);
        let bars = candles(&broker, "cid", "secret", &request("EURUSD", 1, 5))
            .await
            .expect("candles");
        assert_eq!(bars.len(), 1);
        assert!((bars[0].close - 1.07616).abs() < 1e-9, "{}", bars[0].close);
    }

    #[tokio::test]
    async fn xauusd_digits2_decodes_to_3720_05() {
        let broker = broker_with_bar(372_000_000, 5_000);
        let bars = candles(&broker, "cid", "secret", &request("XAUUSD", 9, 2))
            .await
            .expect("candles");
        assert_eq!(bars.len(), 1);
        assert!((bars[0].close - 3720.05).abs() < 1e-9, "{}", bars[0].close);
    }

    #[tokio::test]
    async fn symbols_returns_ids_names_and_digits() {
        let broker = MockCtraderBroker::new();
        let symbols = symbols(&broker, "cid", "secret", 42, true, "tok")
            .await
            .expect("symbols");
        let usdjpy = symbols
            .iter()
            .find(|s| s["symbolName"] == "USDJPY")
            .expect("USDJPY listed");
        assert_eq!(usdjpy["symbolId"], 3);
        assert_eq!(usdjpy["digits"], 3);
        let sent = broker.sent_of(pt::SYMBOLS_LIST_REQ);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["ctidTraderAccountId"], 42);
    }

    #[tokio::test]
    async fn load_connection_resolves_missing_default_account() {
        let mock = MockConfig {
            ctrader_token_row: Some(json!({
                "access_token": "tok",
                "access_token_expires_at": "2999-01-01T00:00:00Z",
                "refresh_token": "refresh-1",
                "default_account_id": 0,
                "is_demo": true,
            })),
            ..MockConfig::default()
        };
        let upstream = MockUpstream::with_config(mock);
        let broker = MockCtraderBroker::new();
        let connected = load_connection(&upstream, &broker, "cid", "secret", "user-1")
            .await
            .expect("connection")
            .expect("connected");
        assert_eq!(connected.default_account_id, 42);
        assert!(connected.default_is_demo);
        assert_eq!(connected.access_token, "tok");
    }

    #[tokio::test]
    async fn load_connection_returns_none_without_grant() {
        let mock = MockConfig {
            ctrader_token_row: None,
            legacy_refresh: String::new(),
            ..MockConfig::default()
        };
        let upstream = MockUpstream::with_config(mock);
        let broker = MockCtraderBroker::new();
        assert!(
            load_connection(&upstream, &broker, "cid", "secret", "user-1")
                .await
                .expect("connection lookup")
                .is_none()
        );
    }

    #[tokio::test]
    async fn broker_error_is_clear_err_not_panic() {
        let broker = MockCtraderBroker::with_config(MockBrokerConfig {
            send_errors: vec![(pt::GET_TRENDBARS_REQ, "ACCESS_DENIED".to_string())],
            ..MockBrokerConfig::default()
        });
        let err = candles(&broker, "cid", "secret", &request("USDJPY", 3, 3))
            .await
            .expect_err("broker error surfaces");
        assert_eq!(err, "ACCESS_DENIED");
        assert_eq!(*broker.opens.lock().unwrap(), 1, "session closed once");
    }
}
