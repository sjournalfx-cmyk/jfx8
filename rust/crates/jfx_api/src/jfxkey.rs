//! Shared JFX API-key helpers (`api/_lib/jfxApiKey.ts`, pure subset).
//!
//! `persistRotatedCtraderToken` is deliberately **not** ported here: it is
//! part of the Phase 2b cTrader grant chain (see AGENTS.md §3a).

use serde_json::{json, Map, Value};

/// cTrader volume cents per lot.
pub const CTRADER_VOLUME_CENTS_PER_LOT: i64 = 10_000_000;
/// cTrader volume cents per unit (large-volume shortcut).
pub const CTRADER_VOLUME_CENTS_PER_UNIT: i64 = 100;

/// Strip scheme prefixes agents add (`Bearer `, `Token `, `ApiKey `, `APIKey `).
#[must_use]
pub fn strip_auth_scheme(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    for scheme in ["bearer", "token", "apikey"] {
        if let Some(rest) = lower.strip_prefix(scheme) {
            if rest.starts_with(char::is_whitespace) {
                return trimmed[trimmed.len() - rest.trim_start().len()..]
                    .trim()
                    .to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Extract a raw JFX key (or cTrader token fallback) from headers.
/// Priority: `X-API-Key` → `Authorization` → `X-Access-Token`.
#[must_use]
pub fn extract_raw_api_key(headers: &[(String, String)]) -> String {
    let pick = |name: &str| -> String {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    for name in ["x-api-key", "authorization", "x-access-token"] {
        let value = pick(name);
        if !value.is_empty() {
            return strip_auth_scheme(&value);
        }
    }
    String::new()
}

/// `true` when the value matches the JFX PAT shape.
#[must_use]
pub fn is_jfx_api_key(value: &str) -> bool {
    crate::apikeys::is_valid_pat_format(value.trim())
}

/// Parse `isDemo` safely (`"false"` must not be truthy).
///
/// Accepts booleans, numbers, and `"true"/"false"/"1"/"0"/"demo"/"live"/"yes"/"no"` etc.
#[must_use]
pub fn parse_is_demo(value: &Value, default_value: bool) -> bool {
    match value {
        Value::Null => default_value,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => {
            let text = s.trim().to_lowercase();
            if text.is_empty() {
                return default_value;
            }
            match text.as_str() {
                "true" | "1" | "yes" | "y" | "demo" | "paper" => true,
                "false" | "0" | "no" | "n" | "live" | "real" => false,
                _ => default_value,
            }
        }
        _ => default_value,
    }
}

/// `trades:write` implies `trades:read` everywhere.
#[must_use]
pub fn has_trade_scope(scopes: &[String], required: &str) -> bool {
    if scopes.iter().any(|s| s == required) {
        return true;
    }
    required == "trades:read" && scopes.iter().any(|s| s == "trades:write")
}

/// Convert lots to cTrader volume cents. Errors on non-positive/non-finite.
pub fn to_volume_cents(volume_lots: f64) -> Result<i64, String> {
    if !volume_lots.is_finite() || volume_lots <= 0.0 {
        return Err("Invalid volume".to_string());
    }
    let multiplier = if volume_lots >= 500.0 {
        CTRADER_VOLUME_CENTS_PER_UNIT as f64
    } else {
        CTRADER_VOLUME_CENTS_PER_LOT as f64
    };
    Ok((volume_lots * multiplier).round() as i64)
}

/// A cTrader account reference.
#[derive(Debug, Clone)]
pub struct CtraderAccountRef {
    /// `ctidTraderAccountId`.
    pub account_id: i64,
    /// Live-account flag when known.
    pub is_live: Option<bool>,
}

/// Result of [`choose_ctrader_account`].
#[derive(Debug, Clone)]
pub struct ChosenAccount {
    /// Chosen account id (0 when none).
    pub account_id: i64,
    /// Matched account when a requested id matched.
    pub matched: Option<CtraderAccountRef>,
    /// Requested account mismatches demo/live.
    pub mismatch: bool,
}

/// Pick the cTrader account to trade on (demo/live aware).
#[must_use]
pub fn choose_ctrader_account(
    accounts: &[CtraderAccountRef],
    is_demo: bool,
    requested_id: Option<i64>,
) -> ChosenAccount {
    if let Some(requested) = requested_id.filter(|id| *id > 0) {
        let matched = accounts.iter().find(|a| a.account_id == requested).cloned();
        let mismatch = matched.as_ref().is_some_and(|a| {
            a.is_live
                .is_some_and(|live| if is_demo { live } else { !live })
        });
        return ChosenAccount {
            account_id: requested,
            matched,
            mismatch,
        };
    }
    if accounts.is_empty() {
        return ChosenAccount {
            account_id: 0,
            matched: None,
            mismatch: false,
        };
    }
    let filtered: Vec<&CtraderAccountRef> = accounts
        .iter()
        .filter(|a| a.is_live.is_some_and(|live| live != is_demo))
        .collect();
    let chosen = filtered.first().copied().unwrap_or(&accounts[0]);
    ChosenAccount {
        account_id: chosen.account_id,
        matched: Some(chosen.clone()),
        mismatch: false,
    }
}

/// Same-host alternative when the requested account lives on the other host.
#[must_use]
pub fn find_alt_account_for_host(
    accounts: &[CtraderAccountRef],
    is_demo: bool,
    exclude_id: Option<i64>,
) -> Option<CtraderAccountRef> {
    accounts
        .iter()
        .find(|a| {
            a.is_live.is_some_and(|live| live != is_demo) && (exclude_id != Some(a.account_id))
        })
        .cloned()
}

/// Mint errors worth retrying once with the global service token.
#[must_use]
pub fn is_fallback_worthy_ctrader_error(message: &str) -> bool {
    let m = message.to_lowercase();
    [
        "access denied",
        "access_denied",
        "invalid_grant",
        "invalid grant",
        "invalid_token",
        "expired",
        "revoked",
        "ch_access_denied",
    ]
    .iter()
    .any(|needle| m.contains(needle))
}

/// Consistent error envelope (`{error, message?, …extra}`).
#[must_use]
pub fn api_key_error(error: &str, message: Option<&str>, extra: Map<String, Value>) -> Value {
    let mut body = json!({ "error": error });
    if let Some(message) = message {
        body["message"] = json!(message);
    }
    if let Value::Object(obj) = &mut body {
        obj.extend(extra);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_is_demo_truth_table() {
        let v = |s: &str| Value::String(s.to_string());
        assert!(parse_is_demo(&v("true"), false));
        assert!(!parse_is_demo(&v("false"), true));
        assert!(parse_is_demo(&v("1"), false));
        assert!(!parse_is_demo(&v("0"), true));
        assert!(parse_is_demo(&v("demo"), false));
        assert!(!parse_is_demo(&v("live"), true));
        assert!(parse_is_demo(&Value::Bool(true), false));
        assert!(!parse_is_demo(&Value::Bool(false), true));
        assert!(parse_is_demo(&json!(1), false));
        assert!(!parse_is_demo(&json!(0), true));
        assert!(parse_is_demo(&Value::Null, true));
        assert!(!parse_is_demo(&Value::Null, false));
        assert!(parse_is_demo(&v(""), true));
        assert!(parse_is_demo(&v("unknown"), true));
    }

    #[test]
    fn volume_conversion_and_account_picking() {
        assert_eq!(to_volume_cents(0.01).unwrap(), 100_000);
        assert_eq!(to_volume_cents(600.0).unwrap(), 60_000);
        assert!(to_volume_cents(0.0).is_err());
        assert!(to_volume_cents(-1.0).is_err());
        assert!(to_volume_cents(f64::NAN).is_err());

        let accounts = vec![
            CtraderAccountRef {
                account_id: 1,
                is_live: Some(true),
            },
            CtraderAccountRef {
                account_id: 2,
                is_live: Some(false),
            },
        ];
        assert_eq!(choose_ctrader_account(&accounts, true, None).account_id, 2);
        assert_eq!(choose_ctrader_account(&accounts, false, None).account_id, 1);
        let picked = choose_ctrader_account(&accounts, true, Some(1));
        assert_eq!(picked.account_id, 1);
        assert!(picked.mismatch);
        assert_eq!(
            find_alt_account_for_host(&accounts, true, Some(1)).map(|a| a.account_id),
            Some(2)
        );
        assert_eq!(choose_ctrader_account(&[], true, None).account_id, 0);
    }

    #[test]
    fn fallback_worthy_and_error_envelope() {
        assert!(is_fallback_worthy_ctrader_error("ACCESS_DENIED"));
        assert!(is_fallback_worthy_ctrader_error("token expired"));
        assert!(!is_fallback_worthy_ctrader_error("network unreachable"));
        let body = api_key_error("bad", Some("detail"), Map::new());
        assert_eq!(body["error"], "bad");
        assert_eq!(body["message"], "detail");
    }

    #[test]
    fn header_extraction_priority() {
        let headers = vec![
            ("authorization".to_string(), "Bearer tok-a".to_string()),
            (
                "x-api-key".to_string(),
                "jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef".to_string(),
            ),
        ];
        assert_eq!(
            extract_raw_api_key(&headers),
            "jfx_pat_abcdefgh_1234567890ABCDEF1234567890abcdef"
        );
        assert!(is_jfx_api_key(&extract_raw_api_key(&headers)));
        assert_eq!(strip_auth_scheme("Token abc"), "abc");
        assert_eq!(strip_auth_scheme("ApiKey xyz"), "xyz");
    }
}
