//! Typed API errors mapping to the exact TS JSON shapes.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Map, Value};

/// An error the handlers return verbatim as `(status, {error, …})`.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP status code.
    pub status: u16,
    /// Body object (always contains `error`).
    pub body: Value,
    /// Extra response headers `(name, value)`.
    pub headers: Vec<(String, String)>,
}

/// Result alias used across handlers.
pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    /// `{"error": message}` with the given status.
    #[must_use]
    pub fn new(status: u16, error: &str) -> Self {
        Self {
            status,
            body: json!({ "error": error }),
            headers: Vec::new(),
        }
    }

    /// `{"error": …, "code": …}` (nvidia/transcribe style).
    #[must_use]
    pub fn coded(status: u16, error: &str, code: &str) -> Self {
        Self {
            status,
            body: json!({ "error": error, "code": code }),
            headers: Vec::new(),
        }
    }

    /// Builder: add a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: String) -> Self {
        self.headers.push((name.to_string(), value));
        self
    }

    /// Builder: merge extra fields into the body object.
    #[must_use]
    pub fn extra(mut self, fields: Map<String, Value>) -> Self {
        if let Value::Object(obj) = &mut self.body {
            obj.extend(fields);
        }
        self
    }

    /// `405 {"error":"Method not allowed"}`.
    #[must_use]
    pub fn method_not_allowed() -> Self {
        Self::new(405, "Method not allowed")
    }
}

impl From<ApiError> for Response {
    fn from(err: ApiError) -> Self {
        let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, Json(err.body)).into_response();
        for (name, value) in err.headers {
            if let (Ok(n), Ok(v)) = (
                name.parse::<axum::http::HeaderName>(),
                value.parse::<axum::http::HeaderValue>(),
            ) {
                response.headers_mut().insert(n, v);
            }
        }
        response
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        Response::from(self)
    }
}
