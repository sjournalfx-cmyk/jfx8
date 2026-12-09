//! Pure cTrader helpers (`api/ctrader/trade.ts`, `api/_lib/jfxApiKey.ts`,
//! `api/_lib/ctraderSession.ts`): payload types, `isDemo` parsing, volume
//! conversion, account picking, raw-key extraction, account mapping.
//! No I/O lives here — everything is deterministic and unit-tested.

use serde_json::{json, Map, Value};

pub use crate::ctrader_pt::pt;

/// One-shot reads/writes the browser terminal may proxy through `action=proxy`.
/// The payload types mirror `BROWSER_PROXY_PAYLOAD_TYPES` in `trade.ts`.
pub const BROWSER_PROXY_PAYLOAD_TYPES: &[i64] = &[
    pt::SYMBOLS_LIST_REQ,
    pt::SYMBOL_BY_ID_REQ,
    pt::SYMBOLS_FOR_CONVERSION_REQ,
    pt::ASSET_LIST_REQ,
    pt::ASSET_CLASS_LIST_REQ,
    pt::SYMBOL_CATEGORY_REQ,
    pt::TRADER_REQ,
    pt::RECONCILE_REQ,
    pt::DEAL_LIST_REQ,
    pt::ORDER_LIST_REQ,
    pt::DEAL_LIST_BY_POSITION_ID_REQ,
    pt::ORDER_LIST_BY_POSITION_ID_REQ,
    pt::ORDER_DETAILS_REQ,
    pt::DEAL_OFFSET_LIST_REQ,
    pt::MARGIN_CALL_LIST_REQ,
    pt::GET_DYNAMIC_LEVERAGE_REQ,
    pt::GET_POSITION_UNREALIZED_PNL_REQ,
    pt::GET_TRENDBARS_REQ,
    pt::GET_TICKDATA_REQ,
    pt::EXPECTED_MARGIN_REQ,
    pt::CASH_FLOW_HISTORY_LIST_REQ,
    pt::GET_CTID_PROFILE_BY_TOKEN_REQ,
    pt::NEW_ORDER_REQ,
    pt::CANCEL_ORDER_REQ,
    pt::AMEND_ORDER_REQ,
    pt::AMEND_POSITION_SLTP_REQ,
    pt::CLOSE_POSITION_REQ,
];

/// Serialize whole floats as JSON integers (JS prints `42`, not `42.0`).
#[must_use]
pub fn int_or_float(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.0e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// JS `Number(value)` coercion for JSON values (`NaN` when not numeric).
#[must_use]
pub fn js_number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        Some(Value::Bool(b)) => f64::from(*b as u8),
        Some(Value::Null) => 0.0,
        _ => f64::NAN,
    }
}

/// First JS-truthy numeric value (`a || b || …` semantics for numbers).
#[must_use]
pub fn first_truthy_number(values: &[Option<&Value>]) -> f64 {
    for value in values {
        let n = js_number(*value);
        if n != 0.0 && !n.is_nan() {
            return n;
        }
    }
    0.0
}

/// Parse `isDemo` safely — `Boolean("false") === true` is the classic bug.
#[must_use]
pub fn parse_is_demo(value: Option<&Value>, default_value: bool) -> bool {
    match value {
        None | Some(Value::Null) => default_value,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(s)) => {
            let lower = s.trim().to_lowercase();
            if lower.is_empty() {
                default_value
            } else if ["true", "1", "yes", "y", "demo", "paper"].contains(&lower.as_str()) {
                true
            } else if ["false", "0", "no", "n", "live", "real"].contains(&lower.as_str()) {
                false
            } else {
                default_value
            }
        }
        Some(_) => default_value,
    }
}

/// Lots (or units ≥500) → cTrader volume units. Throws `Invalid volume`.
pub fn to_volume_cents(volume_lots: f64) -> Result<i64, String> {
    if !volume_lots.is_finite() || volume_lots <= 0.0 {
        return Err("Invalid volume".to_string());
    }
    if volume_lots >= 500.0 {
        Ok((volume_lots * 100.0).round() as i64)
    } else {
        Ok((volume_lots * 10_000_000.0).round() as i64)
    }
}

fn account_id_of(account: &Value) -> f64 {
    js_number(account.get("ctidTraderAccountId"))
}

fn is_live_of(account: &Value) -> Option<bool> {
    account.get("isLive").and_then(Value::as_bool)
}

/// Pick the account to trade on (explicit id wins; else matching demo/live,
/// else first). Returns `(accountId, matched, mismatch)`; id 0 when empty.
#[must_use]
pub fn choose_ctrader_account(
    accounts: &[Value],
    is_demo: bool,
    requested_id: Option<f64>,
) -> (i64, Option<Value>, bool) {
    if let Some(requested) = requested_id {
        if requested.is_finite() && requested > 0.0 {
            let target = accounts
                .iter()
                .find(|a| account_id_of(a) == requested)
                .cloned();
            let mismatch = target.as_ref().is_some_and(|t| {
                is_live_of(t).is_some_and(|live| if is_demo { live } else { !live })
            });
            return (requested as i64, target, mismatch);
        }
    }
    if accounts.is_empty() {
        return (0, None, false);
    }
    let chosen = accounts
        .iter()
        .find(|a| is_live_of(a) == Some(!is_demo))
        .or_else(|| accounts.first())
        .cloned()
        .unwrap_or(Value::Null);
    (account_id_of(&chosen) as i64, Some(chosen), false)
}

/// Same-host alternative when the requested account lives on the other host.
#[must_use]
pub fn find_alt_account_for_host(
    accounts: &[Value],
    is_demo: bool,
    exclude_id: Option<f64>,
) -> Option<Value> {
    accounts
        .iter()
        .find(|a| {
            is_live_of(a) == Some(!is_demo) && exclude_id.map_or(true, |ex| account_id_of(a) != ex)
        })
        .cloned()
}

/// Strip `Bearer `/`Token `/`ApiKey ` scheme prefixes (agents add them).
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

/// Raw credential from `X-API-Key`, then `Authorization`, then `X-Access-Token`
/// (order per `jfxApiKey.ts:extractRawApiKey` — note: differs from apiKeys.ts).
#[must_use]
pub fn extract_raw_api_key(headers: &[(String, String)]) -> String {
    let pick = |name: &str| -> String {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let combined = pick("x-api-key");
    let combined = if combined.is_empty() {
        pick("authorization")
    } else {
        combined
    };
    let combined = if combined.is_empty() {
        pick("x-access-token")
    } else {
        combined
    };
    strip_auth_scheme(&combined)
}

/// Consistent `{error, message?, …}` envelope (`apiKeyError`).
#[must_use]
pub fn api_key_error(
    error: &str,
    message: Option<&str>,
    extra: Option<Map<String, Value>>,
) -> Value {
    let mut body = json!({ "error": error });
    if let Some(message) = message {
        body["message"] = json!(message);
    }
    if let Some(extra) = extra {
        if let Value::Object(obj) = &mut body {
            obj.extend(extra);
        }
    }
    body
}

/// `true` for broker errors meaning the access token itself was rejected.
#[must_use]
pub fn is_invalid_token_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("invalid access token")
        || lower.contains("ch_access_token_invalid")
        || lower.contains("access_token")
}

/// Read one cookie from the `Cookie` header (percent-decoded value).
#[must_use]
pub fn cookie_value(headers: &[(String, String)], name: &str) -> String {
    let raw = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    for pair in raw.split(';') {
        let pair = pair.trim();
        if let Some((k, v)) = pair.split_once('=') {
            if k.trim() == name {
                return percent_decode(v.trim());
            }
        }
    }
    String::new()
}

/// `encodeURIComponent` equivalent (cookie values).
#[must_use]
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// ISO-8601 (millis, `Z`) for an epoch-ms instant.
#[must_use]
pub fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

pub use crate::ctrader_account_map::{map_rest_account, map_ws_account};

#[cfg(test)]
#[path = "ctrader_tests.rs"]
mod tests;
