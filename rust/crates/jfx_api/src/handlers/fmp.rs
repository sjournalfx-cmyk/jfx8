//! `GET /api/fmp/{route}` (`api/fmp/[[route]].ts`).

use axum::extract::{Path, State};
use axum::http::Uri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::auth::require_user;
use crate::handlers::{apply_cors, error_response, parse_query, proxy_query, query_get};
use crate::ratelimit::rate_limit;
use crate::state::AppState;

const FMP_BASE: &str = "https://financialmodelingprep.com/stable";

const ENDPOINT_MAP: &[(&str, &str)] = &[
    ("quote", "/quote"),
    ("profile", "/profile"),
    ("earnings-calendar", "/earnings-calendar"),
    ("treasury-rates", "/treasury-rates"),
    ("key-metrics", "/key-metrics-ttm"),
    ("income-statement", "/income-statement"),
    ("balance-sheet", "/balance-sheet-statement"),
    ("cash-flow", "/cash-flow-statement"),
    ("ratios", "/ratios-ttm"),
    ("financial-growth", "/financial-growth"),
    ("price-change", "/stock-price-change"),
    ("dcf", "/discounted-cash-flow"),
];

const SYMBOL_REQUIRED: &[&str] = &[
    "quote",
    "profile",
    "key-metrics",
    "income-statement",
    "balance-sheet",
    "cash-flow",
    "ratios",
    "financial-growth",
    "price-change",
    "dcf",
];

fn endpoint_for(route: &str) -> Option<&'static str> {
    ENDPOINT_MAP
        .iter()
        .find(|(name, _)| *name == route)
        .map(|(_, ep)| *ep)
}

fn error_message(status: u16, details: &Value) -> String {
    match status {
        401 => "FMP rejected the API key with 401 Unauthorized. Verify the key is active and has access to this endpoint.".into(),
        403 | 404 => "This endpoint requires a paid FMP plan. The free plan provides Quote, Profile, Treasury Rates, and Earnings Calendar.".into(),
        429 => "FMP rate limit reached. Wait a moment and try again.".into(),
        _ => {
            if let Some(msg) = details.get("Error Message").and_then(Value::as_str) {
                msg.to_string()
            } else if let Some(msg) = details.get("message").and_then(Value::as_str) {
                msg.to_string()
            } else {
                format!("FMP returned HTTP {status}.")
            }
        }
    }
}

/// Authenticated FMP proxy (30 req/min per user, degraded-local fallback).
pub async fn fmp_proxy(
    State(state): State<AppState>,
    Path(route): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    finish(&state, &route, &headers, &uri).await
}

/// Bare `/api/fmp` (no slug): the TS `[[route]]` handler saw an
/// `undefined` suffix and answered `Unknown FMP route: undefined`
/// (after the same auth/rate-limit/key gates).
pub async fn fmp_proxy_bare(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    finish(&state, "undefined", &headers, &uri).await
}

async fn finish(state: &AppState, route: &str, headers: &HeaderMap, uri: &Uri) -> Response {
    let raw_query = uri.query().unwrap_or_default().to_string();
    let query = parse_query(&raw_query);
    let mut resp = handle(state, route, headers, &query).await;
    apply_cors(headers, &mut resp);
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().expect("static header value"),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header value"),
    );
    resp
}

async fn handle(
    state: &AppState,
    route: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Response {
    // Wildcard route: TS `getSingle(req.query.route)` kept only the
    // first segment of a multi-segment slug.
    let route = route.split('/').next().unwrap_or(route);
    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        return error_response(auth.status, auth.error.as_deref().unwrap_or("Unauthorized"));
    }
    let user_id = auth.user_id.unwrap_or_default();
    let rl = rate_limit(
        &*state.upstream,
        &state.config,
        &state.local_limiter,
        &format!("fmp:{user_id}"),
        30,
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

    let api_key = state.config.fmp_api_key.clone();
    if api_key.is_empty() {
        return error_response(500, "Missing FMP_API_KEY environment variable");
    }

    let Some(endpoint) = endpoint_for(route) else {
        return error_response(404, &format!("Unknown FMP route: {route}"));
    };
    if SYMBOL_REQUIRED.contains(&route) && query_get(query, "symbol").map_or(true, |s| s.is_empty())
    {
        return error_response(400, "Missing required query param: symbol");
    }

    let url = format!(
        "{FMP_BASE}{endpoint}?{}",
        proxy_query(query, "apikey", &api_key)
    );
    match state.upstream.get_proxy(&url).await {
        Ok(upstream) => {
            let payload: Value = upstream.json_or_null();
            if !upstream.is_ok() {
                (
                    StatusCode::from_u16(upstream.status).unwrap_or(StatusCode::BAD_GATEWAY),
                    Json(json!({
                        "error": error_message(upstream.status, &payload),
                        "status": upstream.status,
                        "details": payload,
                    })),
                )
                    .into_response()
            } else {
                (StatusCode::OK, Json(json!({ "data": payload }))).into_response()
            }
        }
        Err(message) => {
            let mut body = json!({ "error": "Failed to fetch FMP data" });
            body["details"] = json!(message);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(body)).into_response()
        }
    }
}
