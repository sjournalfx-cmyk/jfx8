//! Supabase session verification (`api/_lib/auth.ts`).

use axum::http::HeaderMap;

use crate::config::Config;
use crate::upstream::Upstream;

/// Result of [`require_user`]; mirrors the TS `AuthResult`.
#[derive(Debug, Clone)]
pub struct AuthResult {
    /// Whether a valid user session was presented.
    pub ok: bool,
    /// HTTP status for failures (200 on success).
    pub status: u16,
    /// Error string on failure.
    pub error: Option<String>,
    /// Supabase user id on success.
    pub user_id: Option<String>,
}

impl AuthResult {
    fn fail(status: u16, error: &str) -> Self {
        Self {
            ok: false,
            status,
            error: Some(error.to_string()),
            user_id: None,
        }
    }
}

/// Extract the bearer token from `Authorization` (case-insensitive header
/// name; axum lowercases names already, but tests may not).
#[must_use]
pub fn bearer_token(headers: &HeaderMap) -> String {
    for name in ["authorization", "Authorization"] {
        if let Some(value) = headers.get(name) {
            if let Ok(text) = value.to_str() {
                return strip_bearer(text);
            }
        }
    }
    String::new()
}

fn strip_bearer(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("bearer") {
        let rest = rest.trim_start();
        // Only strip when the scheme is followed by whitespace (TS: /^Bearer\s+/i).
        if rest.len() != lower.len() - 6 {
            return trimmed[trimmed.len() - rest.len()..].trim().to_string();
        }
    }
    trimmed.to_string()
}

/// `true` when an `Authorization` header is present (TS `hasAuthHeader`).
#[must_use]
pub fn has_auth_header(headers: &HeaderMap) -> bool {
    headers.get("authorization").is_some() || headers.get("Authorization").is_some()
}

/// Verify the caller's Supabase session via the upstream trait.
///
/// Mirrors TS: no token → 401 `Missing Authorization header`; unconfigured
/// Supabase → 500; invalid/expired → 401 `Invalid or expired session`.
pub async fn require_user<U: Upstream + ?Sized>(
    upstream: &U,
    config: &Config,
    headers: &HeaderMap,
) -> AuthResult {
    let token = bearer_token(headers);
    if token.is_empty() {
        return AuthResult::fail(401, "Missing Authorization header");
    }
    if !config.supabase_configured() {
        return AuthResult::fail(500, "Supabase is not configured on the server");
    }
    match upstream.supabase_get_user(&token).await {
        Ok(user_id) if !user_id.is_empty() => AuthResult {
            ok: true,
            status: 200,
            error: None,
            user_id: Some(user_id),
        },
        _ => AuthResult::fail(401, "Invalid or expired session"),
    }
}
