//! `GET /api/economic-calendar` (`api/economic-calendar.ts`).

use std::sync::Mutex;

use axum::extract::State;
use axum::http::Uri;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::handlers::{apply_cors, error_response, query_get};
use crate::state::AppState;

const CALENDAR_CACHE_TTL_MS: i64 = 15 * 60 * 1000;

fn normalize_event(item: &Value) -> Option<Value> {
    let date_text = item.get("date").and_then(Value::as_str)?;
    let iso = match chrono::DateTime::parse_from_rfc3339(date_text) {
        Ok(parsed) => parsed.to_rfc3339(),
        Err(_) => chrono::NaiveDateTime::parse_from_str(date_text, "%Y-%m-%dT%H:%M:%S")
            .ok()?
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string(),
    };
    let (date, time) = iso.split_once('T')?;
    Some(json!({
        "event": item.get("title").and_then(Value::as_str).unwrap_or(""),
        "currency": item.get("country").and_then(Value::as_str).unwrap_or(""),
        "date": date,
        "time": time.chars().take(8).collect::<String>(),
        "impact": item.get("impact").and_then(Value::as_str).unwrap_or("Low").to_lowercase(),
        "forecast": item.get("forecast").and_then(Value::as_str).unwrap_or(""),
        "previous": item.get("previous").and_then(Value::as_str).unwrap_or(""),
        "actual": item.get("actual").and_then(Value::as_str).unwrap_or(""),
        "source": "forexfactory-cdn",
    }))
}

fn cached_events(cache: &Mutex<Option<(Vec<Value>, i64)>>) -> Option<Vec<Value>> {
    cache
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(events, _)| events.clone()))
}

fn store_cache(cache: &Mutex<Option<(Vec<Value>, i64)>>, events: Vec<Value>, now_ms: i64) {
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((events, now_ms));
    }
}

/// Public calendar proxy with 15-minute in-memory cache and stale fallback.
pub async fn economic_calendar(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let raw_query = uri.query().unwrap_or_default().to_string();
    let mut response = handle(state, &raw_query).await;
    apply_cors(&headers, &mut response);
    // TS also sets these two headers on every response.
    response.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().expect("static header value"),
    );
    response.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header value"),
    );
    response
}

async fn handle(state: AppState, raw_query: &str) -> Response {
    let query = crate::handlers::parse_query(raw_query);
    let from = query_get(&query, "from").map(ToString::to_string);
    let to = query_get(&query, "to").map(ToString::to_string);
    let now_ms = chrono::Utc::now().timestamp_millis();

    let fresh = {
        let guard = state.calendar_cache.lock().ok();
        guard
            .as_ref()
            .and_then(|g| g.as_ref())
            .filter(|(_, fetched)| now_ms - *fetched < CALENDAR_CACHE_TTL_MS)
            .map(|(events, _)| events.clone())
    };

    let mut all_events: Vec<Value> = if let Some(events) = fresh {
        events
    } else {
        let mut fetched: Vec<Value> = Vec::new();
        if let Ok(raw) = state.upstream.fetch_ff_calendar().await {
            for item in &raw {
                if let Some(event) = normalize_event(item) {
                    fetched.push(event);
                }
            }
            if !fetched.is_empty() {
                store_cache(&state.calendar_cache, fetched.clone(), now_ms);
            }
        }
        if fetched.is_empty() {
            cached_events(&state.calendar_cache).unwrap_or_default()
        } else {
            fetched
        }
    };

    if from.is_some() || to.is_some() {
        let filtered: Vec<Value> = all_events
            .iter()
            .filter(|event| {
                let date = event.get("date").and_then(Value::as_str).unwrap_or("");
                if date.is_empty() {
                    return false;
                }
                if let Some(from) = &from {
                    if date < from.as_str() {
                        return false;
                    }
                }
                if let Some(to) = &to {
                    if date > to.as_str() {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        // TS quirk (preserved): no match → return everything.
        if !filtered.is_empty() {
            all_events = filtered;
        }
    }

    let has_cache = cached_events(&state.calendar_cache).is_some();
    (
        StatusCode::OK,
        Json(json!({
            "data": all_events,
            "source": "ForexFactory CDN",
            "cached": has_cache,
            "timestamp": now_ms,
        })),
    )
        .into_response()
}

/// Shared `OPTIONS` handling (204, empty).
pub fn options_response() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// Wrong-method JSON.
pub fn wrong_method() -> Response {
    error_response(405, "Method not allowed")
}
