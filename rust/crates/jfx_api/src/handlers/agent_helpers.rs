//! Shared helpers for the agent-candles handler.

use axum::http::HeaderMap;
use axum::response::Response;

use crate::apikeys::audit_api_key_call;
use crate::handlers::apply_cors;
use crate::state::AppState;

pub fn with_headers(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert("Content-Type", "application/json".parse().unwrap());
    resp.headers_mut()
        .insert("Access-Control-Allow-Origin", "*".parse().unwrap());
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().unwrap(),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization, X-API-Key, X-Access-Token"
            .parse()
            .unwrap(),
    );
    resp
}

pub async fn audit(
    state: &AppState,
    key_id: Option<&str>,
    user_id: Option<&str>,
    status: u16,
    start_ms: i64,
    headers: &HeaderMap,
) {
    let user_agent = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("AI Agent");
    audit_api_key_call(
        &*state.upstream,
        state.config.service_configured(),
        &crate::apikeys::AuditCall {
            key_id: key_id.map(ToString::to_string),
            user_id: user_id.map(ToString::to_string),
            method: "GET".to_string(),
            path: "/api/ctrader/candles".to_string(),
            status,
            duration_ms: chrono::Utc::now().timestamp_millis() - start_ms,
            user_agent: user_agent.to_string(),
        },
    )
    .await;
}

/// Apply CORS allowlist headers as well (TS uses `*` here; keep both —
/// the `*` from `with_headers` wins when present, matching TS behaviour).
pub fn with_cors(headers: &HeaderMap, resp: &mut Response) {
    apply_cors(headers, resp);
}
