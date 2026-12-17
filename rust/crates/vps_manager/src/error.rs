//! FastAPI-shaped error responses.
//!
//! Three response styles exist in the Python app and all are reproduced:
//!
//! * `{"detail": ...}` JSON with a status code (`HTTPException`),
//! * `422 {"detail": [{type, loc, msg, input}, ...]}` validation lists
//!   (pydantic v2 via FastAPI), and
//! * plain-text `500 Internal Server Error` for unhandled exceptions
//!   (Starlette's ServerErrorMiddleware).
//!
//! Bridge failures map the way `proxy_to_bridge` maps them: HTTP `>= 400`
//! keeps its status and raw body text as `detail`; transport failures become
//! `503 "MT5 bridge unreachable: .."`; a non-JSON 200 body is unhandled in
//! Python, so it becomes the plain 500 here too.

use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::bridge::BridgeError;

/// Every handler returns this result type.
pub type ApiResult = Result<Response, ApiError>;

/// Errors that render exactly like their FastAPI counterparts.
#[derive(Debug)]
pub enum ApiError {
    /// `HTTPException(status, detail)` → `{"detail": detail}`.
    Detail {
        /// HTTP status code.
        status: u16,
        /// Detail message (or raw bridge response text).
        detail: String,
        /// Optional `Allow` header value (405 responses).
        allow: Option<String>,
    },
    /// Pydantic/FastAPI validation list → `422 {"detail": [...]}`.
    Validation(Vec<serde_json::Value>),
    /// Unhandled Python exception → plain-text 500.
    PlainServerError,
    /// Bridge proxy failure, mapped by [`ApiError::from_bridge`].
    Bridge(BridgeError),
}

impl ApiError {
    /// `HTTPException(status, detail)`.
    #[must_use]
    pub fn detail(status: u16, detail: impl Into<String>) -> Self {
        Self::Detail {
            status,
            detail: detail.into(),
            allow: None,
        }
    }

    /// The plain-text unhandled-exception 500.
    #[must_use]
    pub fn plain_server_error() -> Self {
        Self::PlainServerError
    }

    /// `404 {"detail":"Not Found"}`.
    #[must_use]
    pub fn not_found() -> Self {
        Self::detail(404, "Not Found")
    }

    /// `405 {"detail":"Method Not Allowed"}` with an `Allow` header.
    #[must_use]
    pub fn method_not_allowed(allow: &str) -> Self {
        Self::Detail {
            status: 405,
            detail: "Method Not Allowed".to_string(),
            allow: Some(allow.to_string()),
        }
    }

    /// `422 {"detail": [...]}` from collected pydantic-style entries.
    #[must_use]
    pub fn validation(entries: Vec<serde_json::Value>) -> Self {
        Self::Validation(entries)
    }

    /// Map a bridge failure the way `proxy_to_bridge` does.
    #[must_use]
    pub fn from_bridge(err: BridgeError) -> Self {
        Self::Bridge(err)
    }

    /// True for the plain-text 500 style (CORS middleware bypasses these,
    /// matching Starlette's ServerErrorMiddleware-outside-CORS layering).
    #[must_use]
    pub fn is_plain_server_error(&self) -> bool {
        matches!(self, Self::PlainServerError)
    }
}

impl From<BridgeError> for ApiError {
    fn from(err: BridgeError) -> Self {
        Self::Bridge(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Detail {
                status,
                detail,
                allow,
            } => {
                let code =
                    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut resp = (code, Json(json!({ "detail": detail }))).into_response();
                if let Some(allow) = allow {
                    if let Ok(value) = HeaderValue::from_str(&allow) {
                        resp.headers_mut().insert(header::ALLOW, value);
                    }
                }
                resp
            }
            Self::Validation(entries) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "detail": entries })),
            )
                .into_response(),
            Self::PlainServerError => {
                (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
            }
            Self::Bridge(err) => match err {
                BridgeError::Http { status, body } => {
                    ApiError::detail(status, body).into_response()
                }
                BridgeError::Unreachable(msg) => {
                    ApiError::detail(503, format!("MT5 bridge unreachable: {msg}")).into_response()
                }
                BridgeError::InvalidJson(_) => ApiError::plain_server_error().into_response(),
            },
        }
    }
}

/// Require an exact HTTP method, else the FastAPI 405 shape.
pub fn require_method(method: &Method, allowed: &str) -> Result<(), ApiError> {
    if method.as_str() == allowed {
        Ok(())
    } else {
        Err(ApiError::method_not_allowed(allowed))
    }
}

/// Build a JSON response with an explicit status.
#[must_use]
pub fn json_response(status: u16, value: serde_json::Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    (code, Json(value)).into_response()
}
