//! MT5 proxy handlers: account/positions, symbol proxies, order/close,
//! and the legacy sync endpoint.
//!
//! Proxy error mapping is inherited from `proxy_to_bridge` via
//! [`crate::bridge::BridgeError`] → [`crate::error::ApiError`]. `symbol`
//! path segments and the `timeframe` query value are whitelist-validated
//! and percent-encoded (Python interpolated them raw — hardening is a
//! documented divergence for hostile values only).

use axum::body::Bytes;
use axum::extract::{Request, State};
use serde_json::{json, Map, Number, Value};

use crate::error::{json_response, require_method, ApiError, ApiResult};
use crate::state::{now_iso, py_str, AppState};
use crate::validate::{
    encode_component, float_field, parse_body, parse_count, parse_query, path_param, query_value,
    req_string, req_ticket, tri_float_field, validate_symbol, validate_timeframe, BodyMode,
};

async fn body_bytes(req: Request) -> Bytes {
    axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .unwrap_or_default()
}

/// `GET /api/mt5/account`: bridge account merged with manager fields.
pub async fn get_account(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    let account = state.bridge.proxy("GET", "/account", None).await?;
    let Some(account_obj) = account.as_object() else {
        // Python: account.get(...) on a non-dict -> unhandled plain 500.
        return Err(ApiError::plain_server_error());
    };
    let login_id = match account_obj.get("login") {
        None => String::new(),
        Some(value) => py_str(value),
    };
    let matched = state.store.find_by_login(&login_id);
    // Python: `state.last_sync_at if state else now` — a matched state with
    // no sync yet yields null, not now.
    let last_sync_at = match &matched {
        Some(existing) => existing.last_sync_at.clone(),
        None => Some(now_iso()),
    };
    let broker_login = account_obj.get("login").cloned().unwrap_or(Value::Null);
    let broker_server = account_obj.get("server").cloned().unwrap_or(Value::Null);
    let account_name = account_obj.get("name").cloned().unwrap_or(Value::Null);
    let account_type = account_obj.get("company").cloned().unwrap_or(Value::Null);
    let mut root = Map::new();
    root.insert("account".to_string(), account);
    root.insert("broker_login".to_string(), broker_login);
    root.insert("broker_server".to_string(), broker_server);
    root.insert("account_name".to_string(), account_name);
    root.insert("account_type".to_string(), account_type);
    root.insert("account_status".to_string(), json!("Active"));
    root.insert(
        "last_sync_at".to_string(),
        last_sync_at.map_or(Value::Null, Value::String),
    );
    root.insert("broker_sync_enabled".to_string(), json!(true));
    root.insert("mt_terminal_status".to_string(), json!("connected"));
    Ok(json_response(200, Value::Object(root)))
}

/// `GET /api/mt5/positions`: verbatim bridge passthrough.
pub async fn get_positions(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    let positions = state.bridge.proxy("GET", "/positions", None).await?;
    Ok(json_response(200, positions))
}

async fn symbol_proxy(
    state: AppState,
    method: axum::http::Method,
    uri_path: String,
    prefix: &str,
    bridge_prefix: &str,
) -> ApiResult {
    require_method(&method, "GET")?;
    let symbol = path_param(&uri_path, prefix).ok_or_else(ApiError::not_found)?;
    validate_symbol(&symbol)?;
    let path = format!("{bridge_prefix}{}", encode_component(&symbol));
    let value = state.bridge.proxy("GET", &path, None).await?;
    Ok(json_response(200, value))
}

/// `GET /api/mt5/history/{symbol}`.
pub async fn get_history(State(state): State<AppState>, req: Request) -> ApiResult {
    symbol_proxy(
        state,
        req.method().clone(),
        req.uri().path().to_string(),
        "/api/mt5/history/",
        "/history/",
    )
    .await
}

/// `GET /api/mt5/tick/{symbol}`.
pub async fn get_tick(State(state): State<AppState>, req: Request) -> ApiResult {
    symbol_proxy(
        state,
        req.method().clone(),
        req.uri().path().to_string(),
        "/api/mt5/tick/",
        "/tick/",
    )
    .await
}

/// `GET /api/mt5/rates/{symbol}?timeframe=M1&count=100`.
pub async fn get_rates(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    let symbol = path_param(req.uri().path(), "/api/mt5/rates/").ok_or_else(ApiError::not_found)?;
    validate_symbol(&symbol)?;
    let pairs = parse_query(req.uri().query());
    let count_raw = query_value(&pairs, "count").unwrap_or("100");
    let count = parse_count(count_raw)?;
    let timeframe = query_value(&pairs, "timeframe").unwrap_or("M1");
    validate_timeframe(timeframe)?;
    let path = format!(
        "/rates/{}?timeframe={}&count={}",
        encode_component(&symbol),
        encode_component(timeframe),
        encode_component(&count)
    );
    let value = state.bridge.proxy("GET", &path, None).await?;
    Ok(json_response(200, value))
}

/// `POST /api/mt5/order` with `TradeRequest` defaults.
pub async fn place_order(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let headers = req.headers().clone();
    let bytes = body_bytes(req).await;
    let body = parse_body(&bytes, &headers, BodyMode::Required)?;
    let mut errs = Vec::new();
    let symbol = req_string(&body.0, "symbol", &mut errs);
    let volume = float_field(&body.0, "volume", Some(0.01), &mut errs);
    let direction = match body.0.get("direction") {
        None => Some("BUY".to_string()),
        Some(_) => req_string(&body.0, "direction", &mut errs),
    };
    let sl = tri_float_field(&body.0, "sl", &mut errs);
    let tp = tri_float_field(&body.0, "tp", &mut errs);
    if !errs.is_empty() {
        return Err(ApiError::validation(errs));
    }
    let volume = volume.unwrap_or(0.01);
    // Python: a non-finite float (e.g. "inf") dies in JSON serialisation
    // downstream -> unhandled plain 500.
    if !volume.is_finite() || sl.is_non_finite() || tp.is_non_finite() {
        return Err(ApiError::plain_server_error());
    }
    let mut payload = Map::new();
    payload.insert("symbol".to_string(), json!(symbol.unwrap_or_default()));
    payload.insert(
        "volume".to_string(),
        Number::from_f64(volume).map_or(Value::Null, Value::Number),
    );
    payload.insert(
        "direction".to_string(),
        json!(direction.unwrap_or_default()),
    );
    payload.insert("sl".to_string(), sl.to_value());
    payload.insert("tp".to_string(), tp.to_value());
    let value = state
        .bridge
        .proxy("POST", "/order", Some(&Value::Object(payload)))
        .await?;
    Ok(json_response(200, value))
}

/// `POST /api/mt5/close` with `CloseRequest{ticket}`.
pub async fn close_position(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let headers = req.headers().clone();
    let bytes = body_bytes(req).await;
    let body = parse_body(&bytes, &headers, BodyMode::Required)?;
    let mut errs = Vec::new();
    let ticket = req_ticket(&body.0, &mut errs);
    if !errs.is_empty() {
        return Err(ApiError::validation(errs));
    }
    let mut payload = Map::new();
    payload.insert(
        "ticket".to_string(),
        ticket.map_or(Value::Null, Value::Number),
    );
    let value = state
        .bridge
        .proxy("POST", "/close", Some(&Value::Object(payload)))
        .await?;
    Ok(json_response(200, value))
}

/// `POST /api/mt5/sync` (legacy): proxies account+positions, then refuses.
pub async fn legacy_sync(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let _account = state.bridge.proxy("GET", "/account", None).await?;
    let positions = state.bridge.proxy("GET", "/positions", None).await?;
    if !positions.is_object() {
        // Python: positions.get(...) -> AttributeError -> plain 500.
        return Err(ApiError::plain_server_error());
    }
    Ok(json_response(
        200,
        json!({
            "synced": false,
            "status": 401,
            "error": "Unauthenticated legacy sync is disabled"
        }),
    ))
}
