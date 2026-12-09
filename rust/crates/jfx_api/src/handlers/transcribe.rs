//! `POST /api/transcribe` (`api/transcribe.ts`).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};

use crate::auth::require_user;
use crate::handlers::{apply_cors, error_response};
use crate::ratelimit::rate_limit;
use crate::state::AppState;

const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;

/// Authenticated Whisper transcription proxy (20 req/min, 25 MB cap).
pub async fn transcribe_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut resp = handle(&state, &headers, body).await;
    apply_cors(&headers, &mut resp);
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "POST, OPTIONS".parse().expect("static header value"),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header value"),
    );
    resp
}

async fn handle(state: &AppState, headers: &HeaderMap, body: Bytes) -> Response {
    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        return error_response(auth.status, auth.error.as_deref().unwrap_or("Unauthorized"));
    }
    let user_id = auth.user_id.unwrap_or_default();
    let rl = rate_limit(
        &*state.upstream,
        &state.config,
        &state.local_limiter,
        &format!("transcribe:{user_id}"),
        20,
        60_000,
    )
    .await;
    if rl.unavailable {
        return error_response(
            503,
            "Rate limiter is temporarily unavailable. Please try again shortly.",
        );
    }
    if !rl.allowed {
        let mut resp = error_response(
            429,
            "Rate limit exceeded. Please slow down and try again in a moment.",
        );
        resp.headers_mut().insert(
            "Retry-After",
            ((rl.retry_after_ms + 999) / 1000)
                .to_string()
                .parse()
                .expect("static header value"),
        );
        return resp;
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(body.len());
    if content_length > MAX_AUDIO_BYTES {
        return error_response(413, "Audio upload too large");
    }

    let api_key = state.config.openai_api_key.clone();
    if api_key.is_empty() {
        return error_response(500, "OpenAI API key not configured on server");
    }

    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("multipart/form-data")
        .to_string();

    match state
        .upstream
        .transcribe_proxy(&api_key, &content_type, body.to_vec())
        .await
    {
        Ok(upstream) => {
            let status = axum::http::StatusCode::from_u16(upstream.status)
                .unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
            (status, upstream.body).into_response()
        }
        Err(message) => error_response(500, &message),
    }
}
