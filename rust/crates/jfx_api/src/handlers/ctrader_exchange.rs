//! `GET /api/ctrader/exchange` (`api/ctrader/exchange.ts`).
//!
//! Exchanges a single-use authorization `code` for the cTrader token pair,
//! persists the rotation, and sets the httpOnly refresh cookie. Fails fast
//! with 503 *before* burning the code when OAuth/DB config is missing.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::auth::require_user;
use crate::ctrader::{encode_uri_component, iso_from_ms, js_number};
use crate::handlers::{apply_cors, json_response, parse_query, query_get};
use crate::state::AppState;
use crate::upstream::PersistTokenArgs;

const REFRESH_COOKIE: &str = "jfx_ctrader_refresh";
const DEFAULT_ALLOWED_REDIRECT_HOSTS: &[&str] = &[
    "localhost",
    "127.0.0.1",
    "jfxjournal.site",
    "www.jfxjournal.site",
    "jfx8.vercel.app",
];

fn allowed_hosts(config_hosts: &str) -> Vec<String> {
    let mut hosts: Vec<String> = DEFAULT_ALLOWED_REDIRECT_HOSTS
        .iter()
        .map(|h| (*h).to_string())
        .collect();
    for extra in config_hosts.split(',') {
        let host = extra.trim().to_ascii_lowercase();
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

fn is_allowed_redirect_uri(redirect_uri: &str, config_hosts: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(redirect_uri) else {
        return false;
    };
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if !allowed_hosts(config_hosts).contains(&host.to_ascii_lowercase()) {
        return false;
    }
    parsed.path() == "/api/ctrader/callback"
}

fn str_field(body: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| body.get(*k).and_then(Value::as_str))
        .map(ToString::to_string)
}

/// Exchange handler entrypoint (any method; TS checks OPTIONS → GET → 405).
pub async fn exchange(
    State(state): State<AppState>,
    method: axum::http::Method,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let mut resp = if method == axum::http::Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if method != axum::http::Method::GET {
        json_response(405, json!({ "error": "Method not allowed" }))
    } else {
        exchange_get_inner(&state, &headers, &uri).await
    };
    resp.headers_mut().insert(
        "Access-Control-Allow-Methods",
        "GET, OPTIONS".parse().expect("static header"),
    );
    resp.headers_mut().insert(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization"
            .parse()
            .expect("static header"),
    );
    apply_cors(&headers, &mut resp);
    resp
}

async fn exchange_get_inner(state: &AppState, headers: &HeaderMap, uri: &Uri) -> Response {
    let query = parse_query(uri.query().unwrap_or_default());
    let code = query_get(&query, "code").unwrap_or_default().to_string();
    let redirect_uri = query_get(&query, "redirect_uri")
        .unwrap_or_default()
        .to_string();
    if code.is_empty() || redirect_uri.is_empty() {
        return json_response(400, json!({ "error": "Missing code or redirect_uri" }));
    }
    if !is_allowed_redirect_uri(&redirect_uri, &state.config.ctrader_allowed_redirect_hosts) {
        eprintln!("[cTrader] Rejected redirect_uri: {redirect_uri}");
        return json_response(400, json!({ "error": "Invalid redirect_uri" }));
    }

    let auth = require_user(&*state.upstream, &state.config, headers).await;
    if !auth.ok {
        let status = auth.status;
        let error = auth.error.unwrap_or_else(|| "Unauthorized".to_string());
        return json_response(status, json!({ "error": error }));
    }
    let Some(user_id) = auth.user_id else {
        return json_response(401, json!({ "error": "Invalid or expired session" }));
    };

    let client_id = state.config.oauth_client_id().to_string();
    let client_secret = state.config.ctrader_client_secret.clone();
    if client_id.is_empty() || client_secret.is_empty() {
        let mut missing = Vec::new();
        if client_id.is_empty() {
            missing.push("CTRADER_CLIENT_ID");
        }
        if client_secret.is_empty() {
            missing.push("CTRADER_CLIENT_SECRET");
        }
        eprintln!(
            "[cTrader] Missing production OAuth configuration: {}",
            missing.join(", ")
        );
        return json_response(
            503,
            json!({
                "error": "cTrader OAuth is not configured for this deployment",
                "code": "ctrader_oauth_not_configured",
                "missing": missing,
            }),
        );
    }

    // Fail fast BEFORE burning the single-use code (see TS).
    if state.config.supabase_url.is_empty() || state.config.supabase_service_role_key.is_empty() {
        let mut missing = Vec::new();
        if state.config.supabase_url.is_empty() {
            missing.push("SUPABASE_URL");
        }
        if state.config.supabase_service_role_key.is_empty() {
            missing.push("SUPABASE_SERVICE_ROLE_KEY");
        }
        eprintln!(
            "[cTrader] Exchange: missing database configuration: {}",
            missing.join(", ")
        );
        return json_response(
            503,
            json!({
                "error": "cTrader connection cannot be saved: server database is not configured. Please try again later.",
                "code": "ctrader_db_not_configured",
                "missing": missing,
            }),
        );
    }

    let token_resp = match state
        .broker
        .exchange_code(&code, &redirect_uri, &client_id, &client_secret)
        .await
    {
        Ok(resp) => resp,
        Err(err) => return json_response(500, json!({ "error": err })),
    };
    let body = &token_resp.body;
    if !(200..300).contains(&token_resp.status) {
        let err_msg = str_field(body, &["description", "error_description", "error"])
            .unwrap_or_else(|| token_resp.raw.clone());
        eprintln!("cTrader exchange HTTP error: {}", token_resp.status);
        let error_text = if err_msg.is_empty() {
            "Token exchange failed".to_string()
        } else {
            err_msg
        };
        return json_response(
            502,
            json!({
                "error": error_text,
                "status": token_resp.status,
                "details": body.clone(),
            }),
        );
    }
    if body.get("errorCode").is_some_and(|v| !v.is_null()) {
        let err_msg = str_field(body, &["description", "errorCode"])
            .unwrap_or_else(|| "Token exchange failed".to_string());
        return json_response(
            400,
            json!({
                "error": err_msg,
                "errorCode": body.get("errorCode").cloned().unwrap_or(Value::Null),
            }),
        );
    }
    let access_token = str_field(body, &["accessToken", "access_token"]).unwrap_or_default();
    let refresh_token = str_field(body, &["refreshToken", "refresh_token"]).unwrap_or_default();
    if access_token.is_empty() || refresh_token.is_empty() {
        return json_response(
            502,
            json!({ "error": "cTrader exchange returned an incomplete token response" }),
        );
    }

    let expires_raw = js_number(body.get("expiresIn").or_else(|| body.get("expires_in")));
    let expires_seconds = if expires_raw.is_finite() {
        (expires_raw as i64).max(60)
    } else {
        300
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Err(err) = state
        .upstream
        .persist_rotated_token(&PersistTokenArgs {
            user_id: user_id.clone(),
            new_refresh_token: refresh_token.clone(),
            previous_token: None,
            new_access_token: Some(access_token),
            access_token_expires_at: Some(iso_from_ms(now_ms + expires_seconds * 1000)),
        })
        .await
    {
        eprintln!("[cTrader] Exchange: failed to persist token {err}");
        return json_response(
            503,
            json!({
                "error": "Could not securely save the cTrader connection. Please try again.",
                "code": "ctrader_persist_failed",
                "detail": err,
            }),
        );
    }

    let mut resp = Json(json!({ "ok": true })).into_response();
    resp.headers_mut().insert(
        "Set-Cookie",
        format!(
            "{REFRESH_COOKIE}={}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=31536000",
            encode_uri_component(&refresh_token)
        )
        .parse()
        .expect("static cookie value"),
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_allowlist() {
        assert!(is_allowed_redirect_uri(
            "https://www.jfxjournal.site/api/ctrader/callback",
            ""
        ));
        assert!(is_allowed_redirect_uri(
            "http://localhost:5173/api/ctrader/callback",
            ""
        ));
        assert!(!is_allowed_redirect_uri(
            "https://evil.example/api/ctrader/callback",
            ""
        ));
        assert!(!is_allowed_redirect_uri(
            "https://www.jfxjournal.site/other",
            ""
        ));
        assert!(!is_allowed_redirect_uri("not a url", ""));
        assert!(is_allowed_redirect_uri(
            "https://app.example.com/api/ctrader/callback",
            "app.example.com"
        ));
    }
}
