//! `POST|GET /api/charts/render` — annotated candlestick PNG for agents.
//!
//! Auth mirrors the JFX API-key path of `/api/ctrader/trade` /
//! `/api/ctrader/candles`: `X-API-Key` / `Authorization: Bearer jfx_pat_…`
//! verified with the `trades:read` scope and the per-key RPC rate limiter
//! (`verify_api_key(..., enforce_rate_limit=true)`), with a verified
//! browser session as fallback. When the body carries no `bars`, candles
//! are loaded through the same upstream seam as `/api/ctrader/candles`
//! (demo account by default, the connected account's stored default).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use jfx_chart::{Bar as ChartBar, ChartSpec};

use crate::apikeys::{
    audit_api_key_call, extract_raw_key, failure_body, is_valid_pat_format, resolve_symbol_id,
    suggest_symbols, verify_api_key, AuditCall, BrokerSymbol,
};
use crate::auth::require_user;
use crate::handlers::timeframes::resolve_timeframe;
use crate::handlers::{header_pairs, json_response, parse_query, query_get};
use crate::jfxkey::parse_is_demo;
use crate::state::AppState;
use crate::upstream::CtraderCandlesRequest;

/// Chart render endpoint (GET quick auto chart, POST full spec).
pub async fn charts_render(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let mut resp = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if method == Method::GET {
        render_inner(&state, &headers, &uri, None).await
    } else if method == Method::POST {
        render_inner(&state, &headers, &uri, Some(&body)).await
    } else {
        json_response(405, json!({ "error": "method_not_allowed" }))
    };
    for (name, value) in [
        ("Access-Control-Allow-Origin", "*"),
        ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
        (
            "Access-Control-Allow-Headers",
            "Content-Type, Authorization, X-API-Key, X-Access-Token",
        ),
    ] {
        resp.headers_mut().insert(
            name.parse::<axum::http::HeaderName>()
                .expect("static header name"),
            value.parse().expect("static header value"),
        );
    }
    resp
}

fn bad_request(code: &str, message: &str) -> Response {
    json_response(
        400,
        json!({ "ok": false, "error": code, "code": code, "message": message }),
    )
}

fn unauthorized(code: &str, message: &str) -> Response {
    json_response(
        401,
        json!({ "ok": false, "error": code, "message": message }),
    )
}

async fn charts_audit(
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
        &AuditCall {
            key_id: key_id.map(ToString::to_string),
            user_id: user_id.map(ToString::to_string),
            method: "POST".to_string(),
            path: "/api/charts/render".to_string(),
            status,
            duration_ms: chrono::Utc::now().timestamp_millis() - start_ms,
            user_agent: user_agent.to_string(),
        },
    )
    .await;
}

/// Authenticate like the trade/candles key routes. Returns
/// `(user_id, key_id)` or a ready 401/403/429/503 response.
async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, Option<String>), Response> {
    let raw_key = extract_raw_key(&header_pairs(headers));
    if is_valid_pat_format(raw_key.trim()) {
        let verified = verify_api_key(
            &*state.upstream,
            state.config.service_configured(),
            raw_key.trim(),
            "trades:read",
            true,
        )
        .await;
        if let Some((status, body)) = failure_body(&verified) {
            let mut resp = (
                StatusCode::from_u16(status).unwrap_or(StatusCode::UNAUTHORIZED),
                Json(body),
            )
                .into_response();
            if status == 429 {
                resp.headers_mut()
                    .insert("Retry-After", "60".parse().unwrap());
            }
            return Err(resp);
        }
        let crate::apikeys::ApiKeyVerifyResult::Ok(identity) = verified else {
            return Err(unauthorized("invalid_api_key", "API key not recognised."));
        };
        return Ok((identity.user_id, Some(identity.key_id)));
    }
    // Browser-session fallback (web UI).
    let session = require_user(&*state.upstream, &state.config, headers).await;
    if session.ok {
        if let Some(user_id) = session.user_id {
            return Ok((user_id, None));
        }
    }
    if raw_key.trim().is_empty() {
        Err(unauthorized(
            "missing_api_key",
            "Missing X-API-Key or Authorization header. Send X-API-Key: jfx_pat_... or Authorization: Bearer jfx_pat_...",
        ))
    } else {
        Err(unauthorized(
            "invalid_api_key",
            "API key not recognised. Copy the full key from Settings \u{2192} Developer Tools (it starts with jfx_pat_) and send it as X-API-Key or Authorization: Bearer.",
        ))
    }
}

struct ParsedRequest {
    spec: ChartSpec,
    format_json: bool,
    count: i64,
    inline_bars: Option<Vec<ChartBar>>,
    account_id: Option<i64>,
    symbol_id: Option<i64>,
    is_demo: Option<Value>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
}

fn value_ms(value: Option<&Value>) -> Option<i64> {
    let f = value.and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0)?;
    Some(if f < 1e12 {
        (f * 1000.0).round() as i64
    } else {
        f.round() as i64
    })
}

fn parse_post_body(body: &[u8]) -> Result<ParsedRequest, Response> {
    let value: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body).map_err(|_| {
            bad_request("invalid_json", "Request body must be valid JSON.")
        })?
    };
    if !value.is_object() {
        return Err(bad_request(
            "invalid_spec",
            "Request body must be a JSON object.",
        ));
    }
    let format = value
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("png")
        .trim()
        .to_ascii_lowercase();
    let format_json = match format.as_str() {
        "png" => false,
        "json" => true,
        other => {
            return Err(bad_request(
                "invalid_format",
                &format!("format must be \"png\" or \"json\", got '{other}'"),
            ));
        }
    };
    let spec = ChartSpec::from_json_value(&value).map_err(|e| bad_request(e.code(), &e.to_string()))?;
    let count_raw = value
        .get("count")
        .or_else(|| value.get("limit"))
        .and_then(Value::as_f64)
        .unwrap_or(120.0);
    if !count_raw.is_finite() || count_raw < 1.0 {
        return Err(bad_request(
            "invalid_spec",
            "count must be a positive number.",
        ));
    }
    let inline_bars = match value.get("bars") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            if items.len() > jfx_chart::MAX_BARS {
                return Err(bad_request(
                    "too_many_bars",
                    &format!(
                        "bars has {} entries (max {})",
                        items.len(),
                        jfx_chart::MAX_BARS
                    ),
                ));
            }
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                match ChartBar::from_json_value(item) {
                    Ok(bar) => parsed.push(bar),
                    Err(e) => return Err(bad_request(e.code(), &e.to_string())),
                }
            }
            Some(parsed)
        }
        Some(_) => {
            return Err(bad_request(
                "invalid_spec",
                "bars must be an array of {time,open,high,low,close}.",
            ));
        }
    };
    Ok(ParsedRequest {
        spec,
        format_json,
        count: (count_raw as i64).clamp(1, jfx_chart::MAX_BARS as i64),
        inline_bars,
        account_id: value
            .get("accountId")
            .or_else(|| value.get("ctidTraderAccountId"))
            .and_then(Value::as_i64),
        symbol_id: value
            .get("symbolId")
            .or_else(|| value.get("symbol_id"))
            .and_then(Value::as_i64),
        is_demo: value.get("isDemo").cloned(),
        from_ms: value_ms(value.get("from")),
        to_ms: value_ms(value.get("to")),
    })
}

fn parse_get_query(uri: &Uri) -> Result<ParsedRequest, Response> {
    let query = parse_query(uri.query().unwrap_or_default());
    let get = |name: &str| query_get(&query, name).map(ToString::to_string);
    let format = get("format").unwrap_or_else(|| "png".to_string());
    let format_json = match format.trim().to_ascii_lowercase().as_str() {
        "png" => false,
        "json" => true,
        other => {
            return Err(bad_request(
                "invalid_format",
                &format!("format must be \"png\" or \"json\", got '{other}'"),
            ));
        }
    };
    let count: i64 = get("count")
        .or_else(|| get("limit"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|n| n as i64)
        .unwrap_or(120)
        .clamp(1, jfx_chart::MAX_BARS as i64);
    let auto_on = get("auto").map_or(true, |v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
    });
    let lookback = get("lookback")
        .or_else(|| get("swingLookback"))
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 10));
    let swing_labels = match get("swingLabels").or_else(|| get("swing_labels")) {
        None => jfx_chart::SwingLabels::Key,
        Some(v) => match jfx_chart::SwingLabels::parse(&v) {
            Ok(s) => s,
            Err(e) => return Err(bad_request(e.code(), &e.to_string())),
        },
    };
    let style = match get("style") {
        None => jfx_chart::ChartStyle::Target,
        Some(v) => match jfx_chart::ChartStyle::parse(&v) {
            Ok(s) => s,
            Err(e) => return Err(bad_request(e.code(), &e.to_string())),
        },
    };
    let method = match get("method") {
        None if style == jfx_chart::ChartStyle::Target => jfx_chart::AnalysisMethod::Smc,
        None => jfx_chart::AnalysisMethod::SmcLite,
        Some(v) => match jfx_chart::AnalysisMethod::parse(&v) {
            Ok(m) => m,
            Err(e) => return Err(bad_request("invalid_spec", &e)),
        },
    };
    let auto_zone = match get("autoZone").or_else(|| get("auto_zone")) {
        None => true,
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => true,
            "false" | "0" | "no" => false,
            _ => {
                return Err(bad_request(
                    "invalid_spec",
                    "autoZone must be true or false.",
                ));
            }
        },
    };
    let legend = match get("legend") {
        None => false,
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => true,
            "false" | "0" | "no" => false,
            _ => {
                return Err(bad_request(
                    "invalid_spec",
                    "legend must be true or false.",
                ));
            }
        },
    };
    let mut spec = ChartSpec {
        symbol: get("symbol").unwrap_or_default(),
        timeframe: get("timeframe").unwrap_or_else(|| "H1".to_string()),
        title: get("title"),
        width: get("width").and_then(|v| v.parse::<u32>().ok()),
        height: get("height").and_then(|v| v.parse::<u32>().ok()),
        price_axis_right: !get("axis")
            .or_else(|| get("priceAxis"))
            .is_some_and(|v| v.eq_ignore_ascii_case("left")),
        style,
        method,
        auto: if auto_on {
            // 0 = timeframe default (5 on H1, else 3), resolved at render.
            jfx_chart::AutoSpec::On {
                lookback: lookback.unwrap_or(0),
            }
        } else {
            jfx_chart::AutoSpec::Off
        },
        swing_labels,
        auto_zone,
        legend,
        lookback,
        annotations: Vec::new(),
        bars: None,
    };
    if let Some(n) = lookback {
        spec.auto = if auto_on {
            jfx_chart::AutoSpec::On { lookback: n }
        } else {
            jfx_chart::AutoSpec::Off
        };
    }
    let from_ms = get("from")
        .and_then(|v| v.parse::<f64>().ok())
        .and_then(|f| value_ms(Some(&json!(f))));
    let to_ms = get("to")
        .and_then(|v| v.parse::<f64>().ok())
        .and_then(|f| value_ms(Some(&json!(f))));
    Ok(ParsedRequest {
        spec,
        format_json,
        count,
        inline_bars: None,
        account_id: get("accountId")
            .or_else(|| get("ctidTraderAccountId"))
            .and_then(|v| v.parse::<i64>().ok()),
        symbol_id: get("symbolId")
            .or_else(|| get("symbol_id"))
            .and_then(|v| v.parse::<i64>().ok()),
        is_demo: get("isDemo").map(Value::from),
        from_ms,
        to_ms,
    })
}

/// Load bars through the `/api/ctrader/candles` upstream seam.
#[allow(clippy::too_many_arguments)]
async fn load_bars(
    state: &AppState,
    user_id: &str,
    symbol: &str,
    symbol_id: Option<i64>,
    timeframe: &str,
    period: i64,
    count: i64,
    account_id: Option<i64>,
    is_demo_value: Option<&Value>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) -> Result<Vec<ChartBar>, Response> {
    if state.config.ctrader_client_id.is_empty()
        || state.config.ctrader_client_secret.is_empty()
    {
        return Err(json_response(
            503,
            json!({ "ok": false, "error": "ctrader_not_configured", "message": "cTrader credentials not configured on server" }),
        ));
    }
    let connected = match state.upstream.load_ctrader_connection(user_id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return Err(json_response(
                400,
                json!({ "ok": false, "error": "ctrader_not_connected", "message": "Connect cTrader before requesting live candles, or retry with inline bars." }),
            ));
        }
        Err(message) => {
            return Err(json_response(
                400,
                json!({ "ok": false, "error": "ctrader_not_connected", "message": message }),
            ));
        }
    };
    let is_demo = parse_is_demo(
        is_demo_value.unwrap_or(&Value::Null),
        connected.default_is_demo,
    );
    let account_id = account_id
        .filter(|id| *id != 0)
        .unwrap_or(connected.default_account_id);
    let symbols_raw = state
        .upstream
        .ctrader_symbols(account_id, is_demo, &connected.access_token)
        .await
        .map_err(|message| {
            json_response(
                500,
                json!({ "ok": false, "error": "upstream_error", "message": message }),
            )
        })?;
    let symbols: Vec<BrokerSymbol> = symbols_raw.iter().map(BrokerSymbol::from_json).collect();
    let resolved = if let Some(want_id) = symbol_id.filter(|id| *id != 0) {
        match symbols.iter().find(|s| s.symbol_id == want_id) {
            Some(by_id) => crate::apikeys::ResolvedSymbol {
                symbol_id: want_id,
                symbol_name: if by_id.symbol_name.is_empty() {
                    want_id.to_string()
                } else {
                    by_id.symbol_name.clone()
                },
                digits: by_id
                    .digits
                    .unwrap_or(if by_id.symbol_name.contains("JPY") { 3 } else { 5 }),
            },
            None => {
                return Err(bad_request(
                    "symbol_not_found",
                    &format!("symbolId {want_id} not found on account {account_id}"),
                ));
            }
        }
    } else {
        match resolve_symbol_id(&symbols, symbol) {
            Some(r) => r,
            None => {
                let suggestions = suggest_symbols(&symbols, symbol, 5);
                let mut body = json!({
                    "ok": false,
                    "error": "symbol_not_found",
                    "message": format!("Symbol '{symbol}' not found on account {account_id}"),
                });
                if !suggestions.is_empty() {
                    body["suggestions"] = json!(suggestions);
                }
                return Err(json_response(400, body));
            }
        }
    };
    let request = CtraderCandlesRequest {
        access_token: connected.access_token,
        account_id,
        symbol_id: resolved.symbol_id,
        symbol_name: resolved.symbol_name,
        digits: resolved.digits,
        timeframe: timeframe.to_string(),
        period,
        count,
        from_ms,
        to_ms,
        is_demo,
    };
    let mut bars = state
        .upstream
        .ctrader_candles(&request)
        .await
        .map_err(|message| {
            json_response(
                500,
                json!({ "ok": false, "error": "upstream_error", "message": message }),
            )
        })?;
    if bars.is_empty() && from_ms.is_none() && to_ms.is_none() {
        if let Ok(retry) = state.upstream.ctrader_candles(&request).await {
            bars = retry;
        }
    }
    Ok(bars
        .into_iter()
        .map(|b| ChartBar {
            time: b.time,
            open: b.open,
            high: b.high,
            low: b.low,
            close: b.close,
        })
        .collect())
}

async fn render_inner(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: Option<&[u8]>,
) -> Response {
    let start_ms = chrono::Utc::now().timestamp_millis();
    let (user_id, key_id) = match authenticate(state, headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let parsed = match body {
        Some(bytes) => match parse_post_body(bytes) {
            Ok(p) => p,
            Err(resp) => {
                charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
                return resp;
            }
        },
        None => match parse_get_query(uri) {
            Ok(p) => p,
            Err(resp) => {
                charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
                return resp;
            }
        },
    };

    let symbol = parsed.spec.symbol.trim().to_string();
    if symbol.is_empty() && parsed.symbol_id.unwrap_or(0) == 0 {
        charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
        return bad_request(
            "invalid_spec",
            "symbol is required (e.g. \"GBPUSD\"), or pass inline bars with a symbol.",
        );
    }
    if symbol.len() > 32 {
        charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
        return bad_request("invalid_spec", "symbol must be at most 32 characters.");
    }
    let Some((timeframe, period)) = resolve_timeframe(&parsed.spec.timeframe) else {
        charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
        return bad_request(
            "invalid_timeframe",
            &format!("Unknown timeframe '{}'.", parsed.spec.timeframe),
        );
    };

    let bars: Vec<ChartBar> = match parsed.inline_bars {
        Some(b) => b,
        None => {
            match load_bars(
                state,
                &user_id,
                &symbol,
                parsed.symbol_id,
                &timeframe,
                period,
                parsed.count,
                parsed.account_id,
                parsed.is_demo.as_ref(),
                parsed.from_ms,
                parsed.to_ms,
            )
            .await
            {
                Ok(b) => b,
                Err(resp) => {
                    let status = resp.status().as_u16();
                    charts_audit(state, key_id.as_deref(), Some(&user_id), status, start_ms, headers).await;
                    return resp;
                }
            }
        }
    };

    let mut spec = parsed.spec;
    spec.timeframe = timeframe.clone();
    if spec.symbol.trim().is_empty() {
        spec.symbol = symbol.clone();
    }

    let (png, detected, analysis) = match jfx_chart::render_with_analysis(&spec, &bars) {
        Ok(v) => v,
        Err(e) => {
            charts_audit(state, key_id.as_deref(), Some(&user_id), 400, start_ms, headers).await;
            return bad_request(e.code(), &e.to_string());
        }
    };
    let bars_used = jfx_chart::normalise_bars(&bars).len();
    // Hark style shows only the last 110 bars (count still caps loading).
    let bars_shown = if spec.style == jfx_chart::ChartStyle::Hark {
        bars_used.min(jfx_chart::HARK_SHOWN_BARS)
    } else {
        bars_used
    };
    charts_audit(state, key_id.as_deref(), Some(&user_id), 200, start_ms, headers).await;

    if parsed.format_json {
        json_response(
            200,
            json!({
                "ok": true,
                "symbol": spec.symbol,
                "timeframe": timeframe,
                "style": spec.style.as_str(),
                "method": spec.method.as_str(),
                "bars_used": bars_used,
                "bars_shown": bars_shown,
                "detected": detected,
                "analysis": analysis,
                "image_base64": base64_encode(&png),
            }),
        )
    } else {
        let mut resp = png.into_response();
        resp.headers_mut().insert(
            "Content-Type",
            "image/png".parse().expect("static header value"),
        );
        resp.headers_mut().insert(
            "Cache-Control",
            "no-store".parse().expect("static header value"),
        );
        resp
    }
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64_encode;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0x89, b'P', b'N', b'G']), "iVBORw==");
    }
}
