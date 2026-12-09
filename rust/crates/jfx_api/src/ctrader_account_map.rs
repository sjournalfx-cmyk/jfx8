//! Spotware account mapping for the accounts endpoint (split from `ctrader`).

use serde_json::{json, Value};

use crate::ctrader::{int_or_float, js_number};

fn account_id_of(account: &Value) -> f64 {
    js_number(account.get("ctidTraderAccountId"))
}

/// Map one WS `ctidTraderAccount` entry to the accounts-endpoint shape.
#[must_use]
pub fn map_ws_account(acc: &Value) -> Value {
    let num_or = |key: &str| -> Value {
        let n = js_number(acc.get(key));
        if n.is_finite() {
            json!(n)
        } else {
            Value::Null
        }
    };
    let login_raw = acc
        .get("traderLogin")
        .or_else(|| acc.get("login"))
        .cloned()
        .unwrap_or_default();
    let login = match &login_raw {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let name = match acc.get("name").and_then(Value::as_str) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => {
            let suffix = if login_raw.is_null() {
                (account_id_of(acc) as i64).to_string()
            } else {
                login.clone()
            };
            format!("Account #{suffix}")
        }
    };
    let _ = num_or;
    let deposit_asset_id = {
        let n = js_number(acc.get("depositAssetId"));
        if n.is_finite() {
            n
        } else {
            0.0
        }
    };
    json!({
        "ctidTraderAccountId": int_or_float(account_id_of(acc)),
        "login": login,
        "server": acc.get("server").and_then(Value::as_str).unwrap_or(""),
        "isDemo": acc.get("isLive").and_then(Value::as_bool) != Some(true),
        "currency": acc.get("currency").and_then(Value::as_str).unwrap_or("USD"),
        "name": name,
        "depositAssetId": deposit_asset_id,
    })
}

/// Map one Spotware REST account to the accounts-endpoint shape (`None` when
/// the id is not finite — REST entries are filtered in TS).
#[must_use]
pub fn map_rest_account(acc: &Value) -> Option<Value> {
    let id = js_number(acc.get("accountId"));
    if !id.is_finite() {
        return None;
    }
    let scale = 10f64.powf(js_number(acc.get("moneyDigits")).pipe_or(2.0));
    let balance = match acc.get("balance") {
        Some(v) if !v.is_null() => {
            let n = js_number(Some(v));
            if n.is_finite() {
                json!(n / scale)
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    };
    let account_number = acc
        .get("accountNumber")
        .map(js_string_lossy)
        .unwrap_or_default();
    let broker_title = ["brokerTitle", "brokerName"]
        .iter()
        .find_map(|k| acc.get(*k).and_then(Value::as_str))
        .unwrap_or("Account");
    let mut mapped = json!({
        "ctidTraderAccountId": int_or_float(id),
        "login": account_number,
        "server": acc.get("brokerName").and_then(Value::as_str).unwrap_or(""),
        "isDemo": acc.get("live").and_then(Value::as_bool) != Some(true),
        "currency": acc.get("depositCurrency").and_then(Value::as_str).unwrap_or("USD"),
        "name": format!("{broker_title} #{}", if account_number.is_empty() {
            (id as i64).to_string()
        } else { account_number.clone() }),
        "depositAssetId": 0,
    });
    if !balance.is_null() {
        if let Value::Object(obj) = &mut mapped {
            obj.insert("balance".to_string(), balance);
        }
    }
    Some(mapped)
}

trait PipeOr {
    fn pipe_or(self, default: f64) -> f64;
}
impl PipeOr for f64 {
    fn pipe_or(self, default: f64) -> f64 {
        if self.is_finite() {
            self
        } else {
            default
        }
    }
}

fn js_string_lossy(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
