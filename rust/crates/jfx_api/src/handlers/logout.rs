//! `POST /api/ctrader/logout` (`api/_lib/logoutHandler.ts`).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::auth::require_user;
use crate::handlers::apply_cors;
use crate::state::AppState;

const REFRESH_COOKIE: &str = "jfx_ctrader_refresh";

/// Expire the httpOnly refresh cookie and delete the stored token row.
/// Best-effort: never fails the logout.
pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let auth = require_user(&*state.upstream, &state.config, &headers).await;
    if let Some(user_id) = auth.user_id {
        if auth.ok && state.config.service_configured() {
            state.upstream.delete_ctrader_token(&user_id).await;
        }
    }
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    resp.headers_mut()
        .insert("Content-Type", "application/json".parse().unwrap());
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "POST, OPTIONS".parse().unwrap(),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header value"),
    );
    resp.headers_mut().insert(
        "Set-Cookie",
        format!("{REFRESH_COOKIE}=; Max-Age=0; Path=/; HttpOnly; Secure; SameSite=Lax")
            .parse()
            .expect("static cookie value"),
    );
    apply_cors(&headers, &mut resp);
    resp
}
