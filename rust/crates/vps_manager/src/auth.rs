//! `X-API-Key` header auth with a constant-time comparison.
//!
//! Mirrors `verify_key` (`vps-manager-main.py:62-66`): the header is optional
//! at extraction (`auto_error=False`), then a missing/empty key or a
//! mismatched key raises `401 {"detail":"Invalid API key"}`. The comparison
//! is the Rust equivalent of `hmac.compare_digest` on the UTF-8 bytes: no
//! early exit on content (length is folded into the accumulator, as
//! `compare_digest` also leaks length but never content).
//!
//! The middleware runs before every protected handler, which reproduces
//! FastAPI's ordering where the security dependency is evaluated before
//! body/query validation (bad key + bad body → 401, probed).

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::AppState;

/// Constant-time byte equality (no early exit on content).
///
/// ```
/// use vps_manager::auth::constant_time_eq;
/// assert!(constant_time_eq(b"secret", b"secret"));
/// assert!(!constant_time_eq(b"secret", b"secrex"));
/// assert!(!constant_time_eq(b"secret", b"secret-longer"));
/// assert!(constant_time_eq(b"", b""));
/// ```
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: u32 = (a.len() ^ b.len()) as u32;
    let max = a.len().max(b.len());
    for i in 0..max {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u32::from(x ^ y);
        // Keep the loop from being optimised into an early-exit memcmp.
        std::hint::black_box(diff);
    }
    diff == 0
}

/// Auth middleware for all protected routes.
pub async fn auth_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let provided = req
        .headers()
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if provided.is_empty()
        || !constant_time_eq(provided.as_bytes(), state.config.vps_api_key.as_bytes())
    {
        return ApiError::detail(401, "Invalid API key").into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare_cases() {
        assert!(constant_time_eq(b"", b""));
        assert!(constant_time_eq(b"change-me", b"change-me"));
        assert!(!constant_time_eq(b"", b"x"));
        assert!(!constant_time_eq(b"x", b""));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"abcd", b"abc"));
        assert!(!constant_time_eq(b"a", b"b"));
        // Differing only in a late byte still compares unequal.
        assert!(!constant_time_eq(b"prefix-suffix-a", b"prefix-suffix-b"));
    }
}
