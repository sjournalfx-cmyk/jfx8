//! Health and diagnostics handlers (`/health`, `/api/broker/diagnostics`).

use axum::extract::{Request, State};
use serde_json::{json, Map, Value};

use crate::error::{json_response, require_method, ApiResult};
use crate::state::AppState;
use crate::system::{check_bridge_health, check_mt5_process, get_system_info};

/// `GET /health` (public): bridge health or `degraded`, always 200.
pub async fn health(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    match state.bridge.proxy("GET", "/health", None).await {
        Ok(bridge) => Ok(json_response(
            200,
            json!({ "status": "ok", "bridge": bridge }),
        )),
        Err(_) => Ok(json_response(
            200,
            json!({ "status": "degraded", "bridge": "unreachable" }),
        )),
    }
}

/// `GET /api/broker/diagnostics` (auth): system, services, user counts.
pub async fn diagnostics(State(state): State<AppState>, req: Request) -> ApiResult {
    require_method(req.method(), "GET")?;
    let mt5_proc = check_mt5_process(&state.runner).await?;
    let bridge = check_bridge_health(&state.bridge).await;
    let system = get_system_info(&state.runner).await?;
    let (active, connected) = state.store.counts();

    let mut services = Map::new();
    services.insert("mt5_terminal".to_string(), mt5_proc.to_value());
    services.insert("mt5_bridge".to_string(), bridge);
    let mut users = Map::new();
    users.insert("active".to_string(), Value::from(active));
    users.insert("connected".to_string(), Value::from(connected));
    let mut root = Map::new();
    root.insert("system".to_string(), system);
    root.insert("services".to_string(), Value::Object(services));
    root.insert("users".to_string(), Value::Object(users));
    Ok(json_response(200, Value::Object(root)))
}
