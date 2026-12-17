//! Route handlers, one module per Vercel function family.

pub mod agent_candles;
pub mod agent_helpers;
pub mod calendar;
pub mod candles;
pub mod charts;
pub mod ctrader_accounts;
pub mod ctrader_callback;
pub mod ctrader_exchange;
pub mod ctrader_refresh;
pub mod ctrader_trade;
pub mod ctrader_trade_actions;
pub mod ctrader_trade_auth;
pub mod ctrader_trade_flow;
pub mod ctrader_trade_helpers;
pub mod ctrader_trade_manage;
pub mod ctrader_trade_open;
pub mod ctrader_trade_open_locks;
pub mod ctrader_trade_read;
pub mod ctrader_trade_stream;
pub mod finnhub;
pub mod fmp;
pub mod logout;
pub mod nvidia;
pub mod timeframes;
pub mod transcribe;

use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use crate::error::ApiError;

/// JSON response with the given status.
pub fn json_response(status: u16, body: Value) -> Response {
    (
        axum::http::StatusCode::from_u16(status).unwrap_or(axum::http::StatusCode::OK),
        Json(body),
    )
        .into_response()
}

/// Merge CORS headers into a response.
pub fn apply_cors(headers: &HeaderMap, response: &mut Response) {
    for (name, value) in crate::cors::cors_headers(headers) {
        if let (Ok(n), Ok(v)) = (
            name.parse::<axum::http::HeaderName>(),
            value.parse::<axum::http::HeaderValue>(),
        ) {
            response.headers_mut().insert(n, v);
        }
    }
}

/// Standard `{"error": …}` JSON error response.
pub fn error_response(status: u16, error: &str) -> Response {
    ApiError::new(status, error).into_response()
}

/// Collect request headers into `(lowercase-name, value)` pairs.
#[must_use]
pub fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|s| (k.as_str().to_string(), s.to_string()))
        })
        .collect()
}

/// First value of a query parameter.
#[must_use]
pub fn query_get<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Parse a raw query string into pairs (repeated keys kept, first wins on read).
#[must_use]
pub fn parse_query(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Build the upstream query string for proxy routes: every param except
/// `token`/`apikey`/`route`, with the server key inserted first (TS order).
#[must_use]
pub fn proxy_query(query: &[(String, String)], key_name: &str, api_key: &str) -> String {
    let mut params: Vec<(String, String)> = vec![(key_name.to_string(), api_key.to_string())];
    for (key, value) in query {
        if key != "token" && key != "apikey" && key != "route" {
            if let Some(existing) = params.iter_mut().find(|(k, _)| k == key) {
                existing.1.clone_from(value);
            } else {
                params.push((key.clone(), value.clone()));
            }
        }
    }
    let mut out = String::new();
    for (idx, (key, value)) in params.iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        out.push_str(&percent_encode(key));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
}

pub(crate) fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Copy upstream headers except hop-by-hop / framing ones (TS filter list).
#[must_use]
pub fn forwardable_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            ![
                "content-length",
                "connection",
                "transfer-encoding",
                "content-encoding",
            ]
            .contains(&name.to_lowercase().as_str())
        })
        .cloned()
        .collect()
}
