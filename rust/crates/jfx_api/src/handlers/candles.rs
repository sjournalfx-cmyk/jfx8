//! `GET /api/candles` (shared store) and `GET|POST /api/candles/harvest`.
//!
//! Sources: `api/candles/index.ts`, `api/candles/harvest.ts`.

use axum::extract::State;
use axum::http::Uri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::handlers::{apply_cors, error_response, parse_query, query_get};
use crate::state::AppState;

const TIMEFRAME_SECONDS: &[(&str, i64)] = &[
    ("M1", 60),
    ("M2", 120),
    ("M3", 180),
    ("M4", 240),
    ("M5", 300),
    ("M10", 600),
    ("M15", 900),
    ("M30", 1800),
    ("H1", 3600),
    ("H4", 14400),
    ("D1", 86400),
    ("W1", 604800),
    ("MN1", 2592000),
];

fn timeframe_seconds(timeframe: &str) -> i64 {
    TIMEFRAME_SECONDS
        .iter()
        .find(|(name, _)| *name == timeframe)
        .map(|(_, s)| *s)
        .unwrap_or(3600)
}

/// Public read proxy for the shared candle store. 404 while unharvested.
pub async fn get_candles(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let raw_query = uri.query().unwrap_or_default().to_string();
    let query = parse_query(&raw_query);
    let symbol_raw = query_get(&query, "symbol").unwrap_or_default();
    let symbol: String = symbol_raw
        .to_uppercase()
        .chars()
        .filter(|c| *c != '/' && *c != '_')
        .collect();
    let timeframe = query_get(&query, "timeframe")
        .unwrap_or_default()
        .to_uppercase();
    let since: i64 = query_get(&query, "since")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    if symbol.is_empty() || timeframe.is_empty() {
        let mut resp = error_response(400, "symbol and timeframe are required");
        resp.headers_mut()
            .insert("Access-Control-Allow-Origin", "*".parse().unwrap());
        resp.headers_mut().insert(
            "Access-Control-Allow-Methods",
            "GET, OPTIONS".parse().unwrap(),
        );
        return resp;
    }
    if !state.config.service_configured() && state.config.supabase_url.is_empty() {
        return with_cors(error_response(503, "Supabase credentials not configured"));
    }

    let mut resp = match state
        .upstream
        .fetch_candle_series(&symbol, &timeframe)
        .await
    {
        Ok(Some(row)) => series_response(&row, since, &timeframe),
        Ok(None) => error_response(404, "not_found"),
        Err(message) => error_response(500, &message),
    };
    apply_cors(&headers, &mut resp);
    resp.headers_mut()
        .insert("Access-Control-Allow-Origin", "*".parse().unwrap());
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().unwrap(),
    );
    resp
}

fn with_cors(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert("Access-Control-Allow-Origin", "*".parse().unwrap());
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().unwrap(),
    );
    resp
}

fn series_response(row: &Value, since: i64, timeframe: &str) -> Response {
    let bars_raw = row
        .get("bars")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let bars: Vec<Value> = if since > 0 {
        bars_raw
            .iter()
            .filter(|b| {
                b.get("time")
                    .and_then(Value::as_f64)
                    .is_some_and(|t| t > since as f64)
            })
            .cloned()
            .collect()
    } else {
        bars_raw
    };
    let updated_at = row
        .get("updated_at")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let age_ms: Option<i64> = chrono::DateTime::parse_from_rfc3339(updated_at)
        .ok()
        .map(|t| (chrono::Utc::now().timestamp_millis() - t.timestamp_millis()).max(0));
    let tf_ms = timeframe_seconds(timeframe) * 1000;
    let stale = age_ms.map_or(true, |age| age > 2 * tf_ms || age > 24 * 60 * 60 * 1000);
    let age_hours = age_ms.map(|age| ((age as f64 / 3_600_000.0) * 10.0).round() / 10.0);

    let mut resp = (
        StatusCode::OK,
        Json(json!({
            "symbol": row.get("symbol"),
            "timeframe": row.get("timeframe"),
            "bar_count": row.get("bar_count"),
            "last_bar_time": row.get("last_bar_time"),
            "digits": row.get("digits"),
            "updated_at": row.get("updated_at"),
            "stale": stale,
            "age_hours": age_hours,
            "bars": bars,
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert("Cache-Control", "public, max-age=60".parse().unwrap());
    resp
}

/// Harvest trigger auth: Vercel cron (`Bearer CRON_SECRET`) or external
/// pinger (`x-harvest-secret: HARVEST_SECRET`). Fail-closed when unconfigured.
#[must_use]
pub fn harvest_authorized(config: &crate::Config, headers: &HeaderMap) -> bool {
    if !config.cron_secret.is_empty() {
        if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
            if auth == format!("Bearer {}", config.cron_secret) {
                return true;
            }
        }
    }
    if !config.harvest_secret.is_empty() {
        if let Some(provided) = headers
            .get("x-harvest-secret")
            .and_then(|v| v.to_str().ok())
        {
            if provided == config.harvest_secret {
                return true;
            }
        }
    }
    false
}

/// Validate everything the harvest needs before touching the broker so a
/// missing deployment config is a clear 503 instead of a mid-tick 500 (and
/// never burns a single-use refresh token).
async fn harvest_config_error(state: &AppState) -> Option<String> {
    let cfg = &state.config;
    if cfg.ctrader_client_id.trim().is_empty() || cfg.ctrader_client_secret.trim().is_empty() {
        return Some(
            "harvest service account not configured: missing CTRADER_CLIENT_ID / CTRADER_CLIENT_SECRET"
                .to_string(),
        );
    }
    if cfg.ctrader_service_account_id.trim().is_empty()
        || cfg
            .ctrader_service_account_id
            .trim()
            .parse::<i64>()
            .unwrap_or(0)
            == 0
    {
        return Some(
            "harvest service account not configured: missing CTRADER_SERVICE_ACCOUNT_ID"
                .to_string(),
        );
    }
    if cfg.ctrader_service_refresh_token.trim().is_empty() {
        let stored = state
            .upstream
            .service_config_get(crate::ctrader_harvester::SERVICE_REFRESH_KEY)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        if stored.trim().is_empty() {
            return Some(
                "harvest service account not configured: missing CTRADER_SERVICE_REFRESH_TOKEN (env or ctrader_service_config)"
                    .to_string(),
            );
        }
    }
    None
}

/// Cron-driven bounded harvest tick: overlap guard → service session →
/// claim/seed → fetch/merge/store → summary.
pub async fn harvest(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !harvest_authorized(&state.config, &headers) {
        return error_response(401, "Unauthorized");
    }
    if state.config.supabase_url.is_empty() || state.config.supabase_service_role_key.is_empty() {
        return error_response(503, "Supabase service credentials not configured");
    }
    if let Some(message) = harvest_config_error(&state).await {
        return error_response(503, &message);
    }
    match state
        .upstream
        .harvest_tick_with(&state.config, &*state.broker)
        .await
    {
        Ok(outcome) => {
            let mut body = json!({
                "ok": outcome.errors.is_empty(),
                "processed": outcome.processed,
                "remaining": outcome.remaining,
                "errors": outcome.errors,
                "timeCapped": outcome.time_capped,
            });
            if let Some(note) = outcome.note {
                body["note"] = json!(note);
                body["ok"] = json!(true);
            }
            (StatusCode::OK, Json(body)).into_response()
        }
        Err(message) => error_response(500, &message),
    }
}

/// `405` helper for non-GET on `/api/candles`.
pub fn candles_wrong_method() -> Response {
    error_response(405, "Method not allowed")
}

/// Convenience constructor used by tests.
#[must_use]
pub fn not_found() -> ApiError {
    ApiError::new(404, "not_found")
}
