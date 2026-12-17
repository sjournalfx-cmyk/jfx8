//! Broker direct handlers: credentials, sync, status, disconnect.
//!
//! The sync flow preserves Python's branch behaviour exactly (probed):
//!
//! * unknown user → `404 {"detail":"No credentials found for this user"}`;
//! * bridge proxy failures propagate unchanged and leave state untouched
//!   (the Python `except HTTPException: raise` branch — its
//!   `httpx.RequestError` handler is unreachable for proxy calls);
//! * non-dict `/positions` → generic failure: `auth_failed` state +
//!   `500 {"detail":"Sync failed: '<type>' object has no attribute 'get'"}`;
//! * edge-function non-200 → `last_error` set, status forwarded with
//!   `"Sync rejected by edge function: {code}"` detail, state status kept;
//! * edge transport failure → `auth_failed`, `503` detail
//!   `"MT5 bridge unreachable: .."` while `last_error` reads
//!   `"Bridge unreachable: .."` (Python's asymmetric strings, preserved);
//! * edge 200 → `connected`, `last_sync_at`/`connected_at`/`sync_key` set.

use axum::body::Bytes;
use axum::extract::{Request, State};
use serde_json::{json, Map, Value};

use crate::error::{json_response, require_method, ApiError, ApiResult};
use crate::state::{now_iso, py_type_name, AppState};
use crate::system::{check_bridge_health, check_mt5_process};
use crate::validate::{
    missing_entry, opt_string, parse_body, parse_query, path_param, query_value, req_string,
    BodyMode, ParsedBody,
};

async fn body_bytes(req: Request) -> Bytes {
    axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .unwrap_or_default()
}

fn query_loc_user_id() -> Value {
    Value::Array(vec![
        Value::String("query".to_string()),
        Value::String("user_id".to_string()),
    ])
}

/// Parse an optional-model body, merging field errors behind any already
/// collected query errors (FastAPI validates params and body together;
/// a missing body with a bad query is a 422, not the latent 500).
fn parse_optional(
    bytes: &Bytes,
    req_headers: &axum::http::HeaderMap,
    mut prior: Vec<Value>,
) -> Result<ParsedBody, ApiError> {
    match parse_body(bytes, req_headers, BodyMode::Optional) {
        Ok(body) => Ok(body),
        Err(ApiError::Validation(entries)) => {
            prior.extend(entries);
            Err(ApiError::validation(prior))
        }
        Err(ApiError::PlainServerError) if !prior.is_empty() => Err(ApiError::validation(prior)),
        Err(other) => Err(other),
    }
}

/// `POST /api/broker/credentials?user_id=...`.
pub async fn store_credentials(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let pairs = parse_query(req.uri().query());
    let mut errs = Vec::new();
    let user_id = match query_value(&pairs, "user_id") {
        Some(value) => value.to_string(),
        None => {
            errs.push(missing_entry(query_loc_user_id(), Value::Null));
            String::new()
        }
    };
    let headers = req.headers().clone();
    let bytes = body_bytes(req).await;
    let body = parse_optional(&bytes, &headers, errs.clone())?;
    let mut field_errs = errs;
    let server = req_string(&body.0, "server", &mut field_errs);
    let login = req_string(&body.0, "login", &mut field_errs);
    let password = req_string(&body.0, "password", &mut field_errs);
    let id_token = opt_string(&body.0, "id_token", &mut field_errs);
    if !field_errs.is_empty() {
        return Err(ApiError::validation(field_errs));
    }
    state.store.with_user(&user_id, |st| {
        st.server = server.unwrap_or_default();
        st.login = login.unwrap_or_default();
        st.password = password.unwrap_or_default();
        st.status = "credentials_stored".to_string();
        st.last_error = None;
        // Python: `body.id_token or None` (empty string becomes None).
        st.id_token = id_token.filter(|token| !token.is_empty());
    });
    Ok(json_response(
        200,
        json!({ "status": "ok", "message": "Credentials stored" }),
    ))
}

fn account_has_server(account: &Value) -> bool {
    // Python: `if account and "server" in account:` — dict key, list
    // element, or substring for strings; falsy values skip.
    match account {
        Value::Object(map) => map.contains_key("server"),
        Value::Array(items) => items.iter().any(|v| v == &json!("server")),
        Value::String(text) => text.contains("server"),
        _ => false,
    }
}

/// `POST /api/broker/sync` with `SyncBody{user_id, sync_key}`.
pub async fn broker_sync(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let headers = req.headers().clone();
    let bytes = body_bytes(req).await;
    let body = parse_body(&bytes, &headers, BodyMode::Optional)?;
    let mut errs = Vec::new();
    let user_id = req_string(&body.0, "user_id", &mut errs);
    let sync_key = req_string(&body.0, "sync_key", &mut errs);
    if !errs.is_empty() {
        return Err(ApiError::validation(errs));
    }
    let user_id = user_id.unwrap_or_default();
    let sync_key = sync_key.unwrap_or_default();
    let Some(snapshot) = state.store.get(&user_id) else {
        return Err(ApiError::detail(404, "No credentials found for this user"));
    };

    // Bridge failures here propagate with state untouched (Python quirk).
    let account = state.bridge.proxy("GET", "/account", None).await?;
    let positions = state.bridge.proxy("GET", "/positions", None).await?;
    let history = if account_has_server(&account) {
        match state.bridge.proxy("GET", "/history/all", None).await {
            Ok(value) => value,
            Err(_) => json!([]),
        }
    } else {
        json!([])
    };

    let Some(positions_obj) = positions.as_object() else {
        let msg = format!(
            "'{}' object has no attribute 'get'",
            py_type_name(&positions)
        );
        state.store.update(&user_id, |st| {
            st.status = "auth_failed".to_string();
            st.last_error = Some(msg.clone());
        });
        return Err(ApiError::detail(500, format!("Sync failed: {msg}")));
    };

    let now = now_iso();
    let mut payload = Map::new();
    payload.insert("account".to_string(), account);
    payload.insert(
        "openPositions".to_string(),
        positions_obj
            .get("positions")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    payload.insert(
        "trades".to_string(),
        if history.is_array() {
            history
        } else {
            json!([])
        },
    );
    payload.insert("isHeartbeat".to_string(), json!(true));
    payload.insert("timestamp".to_string(), Value::String(now));
    payload.insert("user_id".to_string(), Value::String(user_id.clone()));
    let payload = Value::Object(payload);

    match state
        .bridge
        .post_edge(&payload, &sync_key, snapshot.id_token.as_deref())
        .await
    {
        Ok(200) => {
            let synced_at = now_iso();
            state.store.update(&user_id, |st| {
                st.status = "connected".to_string();
                st.last_sync_at = Some(synced_at.clone());
                st.last_error = None;
                st.sync_key = Some(sync_key.clone());
                if st.connected_at.is_none() {
                    st.connected_at = Some(synced_at.clone());
                }
            });
            Ok(json_response(
                200,
                json!({ "synced": true, "status": 200, "last_sync_at": synced_at }),
            ))
        }
        Ok(code) => {
            let msg = format!("Sync rejected by edge function: {code}");
            state.store.update(&user_id, |st| {
                st.last_error = Some(msg.clone());
            });
            Err(ApiError::detail(code, msg))
        }
        Err(msg) => {
            state.store.update(&user_id, |st| {
                st.status = "auth_failed".to_string();
                st.last_error = Some(format!("Bridge unreachable: {msg}"));
            });
            Err(ApiError::detail(
                503,
                format!("MT5 bridge unreachable: {msg}"),
            ))
        }
    }
}

/// `GET /api/broker/status/{user_id}`.
pub async fn broker_status(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    let user_id =
        path_param(req.uri().path(), "/api/broker/status/").ok_or_else(ApiError::not_found)?;
    let Some(snapshot) = state.store.get(&user_id) else {
        return Ok(json_response(
            200,
            json!({
                "connected": false,
                "mt_terminal_status": "disconnected",
                "broker_sync_enabled": false
            }),
        ));
    };
    let bridge = check_bridge_health(&state.bridge).await;
    let mt5_proc = check_mt5_process(&state.runner).await?;
    let bridge_reachable = bridge
        .as_object()
        .and_then(|map| map.get("reachable").cloned())
        .unwrap_or(Value::Null);
    let connected = snapshot.status == "connected";
    let opt = |value: &Option<String>| value.clone().map_or(Value::Null, Value::String);
    let mut root = Map::new();
    root.insert("connected".to_string(), Value::Bool(connected));
    root.insert(
        "mt_terminal_status".to_string(),
        Value::String(snapshot.status.clone()),
    );
    root.insert("broker_sync_enabled".to_string(), Value::Bool(connected));
    root.insert("broker_server".to_string(), Value::String(snapshot.server));
    root.insert("broker_login".to_string(), Value::String(snapshot.login));
    root.insert("last_sync_at".to_string(), opt(&snapshot.last_sync_at));
    root.insert("last_error".to_string(), opt(&snapshot.last_error));
    root.insert("bridge_reachable".to_string(), bridge_reachable);
    root.insert("mt5_running".to_string(), Value::Bool(mt5_proc.running));
    root.insert("account".to_string(), Value::Null);
    Ok(json_response(200, Value::Object(root)))
}

/// `POST /api/broker/disconnect/{user_id}` (always ok, even unknown users).
pub async fn broker_disconnect(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "POST")?;
    let user_id =
        path_param(req.uri().path(), "/api/broker/disconnect/").ok_or_else(ApiError::not_found)?;
    state.store.update(&user_id, |st| {
        st.status = "disconnected".to_string();
        st.last_error = None;
        st.connected_at = None;
    });
    Ok(json_response(
        200,
        json!({ "status": "ok", "message": "Disconnected" }),
    ))
}
