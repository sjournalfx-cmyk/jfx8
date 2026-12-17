//! JFX personal API keys (`api/_lib/apiKeys.ts`).
//!
//! Token format `jfx_pat_<8 lowercase-alnum>_<32 alnum>`, sha256 storage,
//! `*:write` ⇒ matching `*:read` scope implication, order-param
//! canonicalization for idempotency hashing, and broker symbol resolution.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// One `api_keys` row (subset of columns the verifier reads).
#[derive(Debug, Clone, Default)]
pub struct ApiKeyRow {
    /// Key id.
    pub id: String,
    /// Owning user id.
    pub user_id: String,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// Expiry (ISO-8601), if any.
    pub expires_at: Option<String>,
    /// Status (`active` expected when present).
    pub status: Option<String>,
    /// Revocation timestamp, if any.
    pub revoked_at: Option<String>,
}

impl ApiKeyRow {
    /// Parse from a PostgREST JSON row.
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let get_str = |k: &str| {
            value
                .get(k)
                .and_then(Value::as_str)
                .map(ToString::to_string)
        };
        Self {
            id: value
                .get("id")
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default(),
            user_id: get_str("user_id").unwrap_or_default(),
            scopes: value
                .get("scopes")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            expires_at: get_str("expires_at"),
            status: get_str("status"),
            revoked_at: get_str("revoked_at"),
        }
    }
}

/// Verified key identity.
#[derive(Debug, Clone)]
pub struct ApiKeyIdentity {
    /// Key id.
    pub key_id: String,
    /// Owning user id.
    pub user_id: String,
    /// Granted scopes.
    pub scopes: Vec<String>,
}

/// Verification outcome; failure carries HTTP status + error + scope hints.
#[derive(Debug, Clone)]
pub enum ApiKeyVerifyResult {
    /// Key verified.
    Ok(ApiKeyIdentity),
    /// Verification failed with a response-ready descriptor.
    Fail {
        /// HTTP status.
        status: u16,
        /// Error code.
        error: String,
        /// Required scope (403 only).
        need: Option<String>,
        /// Held scopes (403 only).
        have: Vec<String>,
        /// Human hint (403 only).
        hint: Option<String>,
    },
}

/// `true` when `raw` matches `^jfx_pat_[a-z0-9]{8}_[A-Za-z0-9]{32}$`.
#[must_use]
pub fn is_valid_pat_format(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("jfx_pat_") else {
        return false;
    };
    let Some((head, tail)) = rest.split_once('_') else {
        return false;
    };
    head.len() == 8
        && head
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && tail.len() == 32
        && tail.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// sha256 hex of a raw PAT (matches `generate_api_key` storage).
#[must_use]
pub fn hash_api_key(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    hex::encode(digest)
}

/// Pull the raw credential from `Authorization` / `X-API-Key` / `X-Access-Token`.
#[must_use]
pub fn extract_raw_key(headers: &[(String, String)]) -> String {
    let pick = |name: &str| -> String {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let raw = pick("authorization");
    let raw = if raw.is_empty() {
        pick("x-api-key")
    } else {
        raw
    };
    let raw = if raw.is_empty() {
        pick("x-access-token")
    } else {
        raw
    };
    strip_bearer_scheme(&raw)
}

fn strip_bearer_scheme(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("bearer") {
        if rest.starts_with(char::is_whitespace) {
            return trimmed[trimmed.len() - rest.trim_start().len()..]
                .trim()
                .to_string();
        }
    }
    trimmed.to_string()
}

/// Every `*:write` implies its matching `*:read` — nothing else does.
#[must_use]
pub fn check_scopes(have: &[String], required: &str) -> bool {
    if have.iter().any(|s| s == required) {
        return true;
    }
    have.iter().any(|held| scope_implies(held, required))
}

fn scope_implies(held: &str, required: &str) -> bool {
    matches!(
        (held, required),
        ("trades:write", "trades:read")
            | ("notes:write", "notes:read")
            | ("checklists:write", "checklists:read")
            | ("locks:write", "locks:read")
    )
}

/// Parameters of an order for idempotency hashing.
#[derive(Debug, Clone)]
pub struct OrderParams {
    /// Account id.
    pub account_id: i64,
    /// Symbol id.
    pub symbol_id: i64,
    /// Side string (any casing).
    pub side: String,
    /// Order type enum.
    pub order_type: i64,
    /// Volume in cents.
    pub volume_cents: i64,
    /// Optional limit price.
    pub limit_price: Option<f64>,
    /// Optional stop price.
    pub stop_price: Option<f64>,
    /// Optional stop loss.
    pub stop_loss: Option<f64>,
    /// Optional take profit.
    pub take_profit: Option<f64>,
}

fn norm_number(value: Option<f64>) -> String {
    match value {
        Some(v) if v.is_finite() => {
            // TS: String(Number(v)) — serde_json prints like JS for our inputs.
            let text = serde_json::to_string(&v).unwrap_or_default();
            text.trim_matches('"').to_string()
        }
        _ => String::new(),
    }
}

/// Stable canonical form of an order's identity (fixed key order).
#[must_use]
pub fn canonical_order_params(params: &OrderParams) -> String {
    [
        format!("account:{}", params.account_id),
        format!("symbol:{}", params.symbol_id),
        format!("side:{}", params.side.to_lowercase()),
        format!("type:{}", params.order_type),
        format!("vol:{}", params.volume_cents),
        format!("lp:{}", norm_number(params.limit_price)),
        format!("sp:{}", norm_number(params.stop_price)),
        format!("sl:{}", norm_number(params.stop_loss)),
        format!("tp:{}", norm_number(params.take_profit)),
    ]
    .join("|")
}

/// sha256 hex of [`canonical_order_params`].
#[must_use]
pub fn hash_order_params(params: &OrderParams) -> String {
    let digest = Sha256::digest(canonical_order_params(params).as_bytes());
    hex::encode(digest)
}

/// Verify a JFX PAT end-to-end (format → lookup → expiry → revocation →
/// scope → rate limit). Mirrors TS `verifyApiKey` failure semantics,
/// including that lookup transport errors collapse to `401 invalid_api_key`.
pub async fn verify_api_key<U: crate::upstream::Upstream + ?Sized>(
    upstream: &U,
    supabase_configured: bool,
    raw_key: &str,
    required_scope: &str,
    enforce_rate_limit: bool,
) -> ApiKeyVerifyResult {
    if !supabase_configured {
        return fail(503, "Database service not configured");
    }
    if !is_valid_pat_format(raw_key) {
        return fail(401, "invalid_api_key");
    }
    let key_hash = hash_api_key(raw_key);
    let row: Option<ApiKeyRow> = upstream.fetch_api_key_row(&key_hash).await.ok().flatten();
    let Some(row) = row else {
        return fail(401, "invalid_api_key");
    };
    if let Some(expires) = &row.expires_at {
        if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(expires) {
            if parsed.timestamp_millis() <= chrono::Utc::now().timestamp_millis() {
                return fail(401, "expired_api_key");
            }
        }
    }
    let revoked = row.revoked_at.is_some() || row.status.as_deref().is_some_and(|s| s != "active");
    if revoked {
        return fail(401, "revoked_api_key");
    }
    if !check_scopes(&row.scopes, required_scope) {
        let hint = if required_scope.ends_with(":write") {
            format!("Recreate the key in Settings → Developer Tools with {required_scope} enabled")
        } else {
            format!("Requires {required_scope} (or the matching :write scope)")
        };
        return ApiKeyVerifyResult::Fail {
            status: 403,
            error: "insufficient_scope".to_string(),
            need: Some(required_scope.to_string()),
            have: row.scopes.clone(),
            hint: Some(hint),
        };
    }
    let identity = ApiKeyIdentity {
        key_id: row.id.clone(),
        user_id: row.user_id.clone(),
        scopes: row.scopes.clone(),
    };
    if enforce_rate_limit {
        match upstream
            .rpc_consume_api_key_rate_limit(&identity.user_id, &identity.key_id)
            .await
        {
            Ok(true) => {}
            Ok(false) => return fail(429, "rate_limited"),
            Err(()) => return fail(503, "rate_limiter_unavailable"),
        }
    }
    upstream.touch_api_key(&identity.key_id).await;
    ApiKeyVerifyResult::Ok(identity)
}

fn fail(status: u16, error: &str) -> ApiKeyVerifyResult {
    ApiKeyVerifyResult::Fail {
        status,
        error: error.to_string(),
        need: None,
        have: Vec::new(),
        hint: None,
    }
}

/// Failure descriptor → `(status, body)` JSON (callers may add `Retry-After`).
#[must_use]
pub fn failure_body(result: &ApiKeyVerifyResult) -> Option<(u16, Value)> {
    match result {
        ApiKeyVerifyResult::Ok(_) => None,
        ApiKeyVerifyResult::Fail {
            status,
            error,
            need,
            have,
            hint,
        } => {
            let mut body = json!({ "error": error });
            if let Some(need) = need {
                body["need"] = json!(need);
            }
            if !have.is_empty() {
                body["have"] = json!(have);
            }
            if error == "rate_limited" {
                body["retry_after"] = json!(60);
            }
            let _ = hint;
            Some((*status, body))
        }
    }
}

pub use crate::apikeys_audit::{audit_api_key_call, AuditCall};

#[cfg(test)]
#[path = "apikeys_tests.rs"]
mod tests;

pub use crate::apikeys_symbols::{
    resolve_symbol_id, suggest_symbols, BrokerSymbol, ResolvedSymbol,
};
