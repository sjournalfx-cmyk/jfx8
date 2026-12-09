//! `POST /api/nvidia` (+ `{zen:true}` → `api/_lib/zenHandler.ts`).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::auth::require_user;
use crate::error::ApiError;
use crate::handlers::{apply_cors, error_response, forwardable_headers};
use crate::ratelimit::rate_limit;
use crate::state::AppState;

const NVIDIA_CHAT_URL: &str = "https://integrate.api.nvidia.com/v1/chat/completions";
const MAX_TOKENS_CLAMP: i64 = 4096;
const MAX_BODY_BYTES: usize = 512 * 1024;

const ZEN_CHAT_URL: &str = "https://opencode.ai/zen/v1/chat/completions";
const ZEN_RESPONSES_URL: &str = "https://opencode.ai/zen/v1/responses";
const RESPONSES_MODELS: &[&str] = &[
    "muse-spark-1.3-contributor-free",
    "muse-spark-1.2-contributor-free",
];

fn zen_free_remap(model: &str) -> Option<&'static str> {
    Some(match model {
        "big-pickle" | "ling-3.0-flash-fin-free" => "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
        "mimo-v2.5-free" => "meta/llama-3.2-11b-vision-instruct",
        "nemotron-3-ultra-free" => "nvidia/nemotron-3-super-120b-a12b",
        "nemotron-3.5-lightning-free" => "nvidia/nemotron-3.5-lightning-30b-a3b",
        "muse-spark-1.3-contributor-free" | "muse-spark-1.2-contributor-free" => {
            "openai/gpt-oss-20b"
        }
        _ => return None,
    })
}

fn object_body(raw: &Bytes) -> Value {
    serde_json::from_slice::<Value>(raw)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()))
}

/// `POST /api/nvidia` — paid AI proxy; `{zen:true}` dispatches to Zen mode.
pub async fn nvidia_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut resp = handle(&state, &headers, &body).await;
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

async fn handle(state: &AppState, headers: &HeaderMap, body: &Bytes) -> Response {
    let mut value = object_body(body);
    if value.get("zen").and_then(Value::as_bool) == Some(true) {
        return zen_handle(state, headers, &mut value).await;
    }

    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        let mut err = ApiError::coded(
            auth.status,
            auth.error.as_deref().unwrap_or("Unauthorized"),
            "auth_required",
        );
        err.body["code"] = json!("auth_required");
        return err.into_response();
    }
    let user_id = auth.user_id.unwrap_or_default();
    let rl = rate_limit(
        &*state.upstream,
        &state.config,
        &state.local_limiter,
        &format!("nvidia:{user_id}"),
        60,
        60_000,
    )
    .await;
    if rl.unavailable {
        return ApiError::coded(
            503,
            "Rate limiter is temporarily unavailable. Please try again shortly.",
            "rate_limiter_unavailable",
        )
        .into_response();
    }
    let degraded = rl.degraded;
    if !rl.allowed {
        let mut resp = ApiError::coded(
            429,
            "Rate limit exceeded. Please slow down and try again in a moment.",
            "rate_limited",
        )
        .into_response();
        resp.headers_mut().insert(
            "Retry-After",
            ((rl.retry_after_ms + 999) / 1000)
                .to_string()
                .parse()
                .expect("static header value"),
        );
        if degraded {
            resp.headers_mut()
                .insert("x-jfx-ratelimit", "degraded".parse().unwrap());
        }
        return resp;
    }

    let api_key = state.config.nvidia_api_key.clone();
    if api_key.is_empty() {
        return ApiError::coded(
            500,
            "NVIDIA API key is not configured on the server",
            "ai_not_configured",
        )
        .into_response();
    }

    if let Some(max_tokens) = value.get("max_tokens").and_then(Value::as_i64) {
        if max_tokens > MAX_TOKENS_CLAMP {
            value["max_tokens"] = json!(MAX_TOKENS_CLAMP);
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(body.len());
    if content_length > MAX_BODY_BYTES {
        return ApiError::coded(413, "Request body too large", "request_too_large").into_response();
    }

    match state
        .upstream
        .post_proxy(NVIDIA_CHAT_URL, &api_key, &value)
        .await
    {
        Ok(upstream) => passthrough(upstream, degraded),
        Err(message) => {
            let timed_out = message.to_lowercase().contains("timeout")
                || message.to_lowercase().contains("timed out");
            ApiError::coded(
                if timed_out { 504 } else { 500 },
                if timed_out {
                    "The AI upstream took too long to respond"
                } else {
                    "Failed to proxy request to NVIDIA"
                },
                if timed_out {
                    "upstream_timeout"
                } else {
                    "proxy_failed"
                },
            )
            .extra({
                let mut m = serde_json::Map::new();
                m.insert("details".to_string(), json!(message));
                m
            })
            .into_response()
        }
    }
}

/// Buffered passthrough: status + forwardable headers + raw body bytes.
fn passthrough(upstream: crate::upstream::UpstreamResponse, degraded: bool) -> Response {
    let status = StatusCode::from_u16(upstream.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp = (status, upstream.body.clone()).into_response();
    for (name, value) in forwardable_headers(&upstream.headers) {
        if let (Ok(n), Ok(v)) = (
            name.parse::<axum::http::HeaderName>(),
            value.parse::<axum::http::HeaderValue>(),
        ) {
            resp.headers_mut().insert(n, v);
        }
    }
    if degraded {
        resp.headers_mut()
            .insert("x-jfx-ratelimit", "degraded".parse().unwrap());
    }
    resp
}

async fn zen_handle(state: &AppState, headers: &HeaderMap, body: &mut Value) -> Response {
    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        return error_response(auth.status, auth.error.as_deref().unwrap_or("Unauthorized"));
    }
    let user_id = auth.user_id.unwrap_or_default();
    let rl = rate_limit(
        &*state.upstream,
        &state.config,
        &state.local_limiter,
        &format!("zen:{user_id}"),
        60,
        60_000,
    )
    .await;
    if rl.unavailable {
        return error_response(503, "Rate limiter unavailable");
    }
    if !rl.allowed {
        let mut resp = error_response(429, "Rate limit exceeded");
        resp.headers_mut().insert(
            "Retry-After",
            ((rl.retry_after_ms + 999) / 1000)
                .to_string()
                .parse()
                .expect("static header value"),
        );
        return resp;
    }

    let api_key = state.config.opencode_zen_api_key.clone();
    if api_key.is_empty() {
        return error_response(500, "Zen API key not configured");
    }

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some(mapped) = zen_free_remap(&model) {
        body["model"] = json!(mapped);
        if !state.config.nvidia_api_key.is_empty() {
            return match state
                .upstream
                .post_proxy(NVIDIA_CHAT_URL, &state.config.nvidia_api_key.clone(), body)
                .await
            {
                Ok(upstream) => passthrough(upstream, false),
                Err(message) => error_response(500, &format!("NVIDIA proxy failed: {message}")),
            };
        }
    }

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (upstream_body, upstream_url) = if RESPONSES_MODELS.contains(&model.as_str()) {
        let input = body
            .get("messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .map(|m| {
                        format!(
                            "{}: {}",
                            m.get("role").and_then(Value::as_str).unwrap_or(""),
                            m.get("content").and_then(Value::as_str).unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        (
            json!({
                "model": model,
                "input": input,
                "stream": body.get("stream").and_then(Value::as_bool).unwrap_or(false),
                "max_output_tokens": body.get("max_tokens").cloned().unwrap_or(json!(800)),
            }),
            ZEN_RESPONSES_URL,
        )
    } else {
        (body.clone(), ZEN_CHAT_URL)
    };

    match state
        .upstream
        .post_proxy(upstream_url, &api_key, &upstream_body)
        .await
    {
        Ok(upstream) => passthrough(upstream, false),
        Err(message) => {
            let mut body_json = json!({ "error": "Zen proxy failed" });
            body_json["details"] = json!(message);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(body_json)).into_response()
        }
    }
}
