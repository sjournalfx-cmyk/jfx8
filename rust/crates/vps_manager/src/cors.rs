//! CORS middleware replicating Starlette's `CORSMiddleware` for the Python
//! configuration `allow_origins=["*"]`, `allow_credentials=True`,
//! `allow_methods=["*"]`, `allow_headers=["*"]` (probed live):
//!
//! * Simple requests: the request `Origin` is reflected in
//!   `Access-Control-Allow-Origin` (Starlette reflects, rather than sending
//!   `*`, when credentials are allowed), plus
//!   `Access-Control-Allow-Credentials: true` and `Vary: Origin`.
//! * `Vary: Origin` is added to every response, even without an `Origin`.
//! * Preflight (`OPTIONS` + `Origin` + `Access-Control-Request-Method`):
//!   short-circuits with `200 OK` (plain text), the expanded method list
//!   `DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT, QUERY`,
//!   `Access-Control-Max-Age: 600`, reflected request headers when present,
//!   and Starlette's long `Vary` value. Preflight never reaches auth.
//! * Plain-text 500s (unhandled Python exceptions) carry **no** CORS
//!   headers in Python because ServerErrorMiddleware sits outside
//!   CORSMiddleware; reproduced by skipping injection for those responses.

use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

const ALLOW_METHODS: &str = "DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT, QUERY";
const PREFLIGHT_VARY: &str = "Origin, Access-Control-Request-Method, \
    Access-Control-Request-Headers, Access-Control-Request-Private-Network";

fn is_plain_500(resp: &Response) -> bool {
    if resp.status() != StatusCode::INTERNAL_SERVER_ERROR {
        return false;
    }
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/plain"))
}

fn add_vary_origin(headers: &mut HeaderMap) {
    match headers.get(header::VARY) {
        Some(existing) => {
            let text = existing.to_str().unwrap_or_default();
            if !text.split(',').any(|part| part.trim() == "Origin") {
                let merged = format!("{text}, Origin");
                if let Ok(value) = HeaderValue::from_str(&merged) {
                    headers.insert(header::VARY, value);
                }
            }
        }
        None => {
            headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
}

/// CORS middleware (outermost layer).
pub async fn cors_middleware(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let headers = req.headers().clone();
    let origin = headers.get(header::ORIGIN).cloned();
    let request_method = headers.get("access-control-request-method").cloned();
    let request_headers = headers.get("access-control-request-headers").cloned();

    let is_preflight = method == Method::OPTIONS && origin.is_some() && request_method.is_some();
    if is_preflight {
        let mut resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::VARY, PREFLIGHT_VARY)
            .header("access-control-allow-methods", ALLOW_METHODS)
            .header("access-control-max-age", "600")
            .header("access-control-allow-credentials", "true")
            .body(axum::body::Body::from("OK"))
            .unwrap_or_else(|_| Response::new(axum::body::Body::from("OK")));
        if let Some(origin) = origin {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        }
        if let Some(requested) = request_headers {
            resp.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested);
        }
        return resp;
    }

    let mut resp = next.run(req).await;
    if is_plain_500(&resp) {
        return resp;
    }
    let headers = resp.headers_mut();
    add_vary_origin(headers);
    if let Some(origin) = origin {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
    }
    resp
}
