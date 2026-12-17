//! CORS origin allowlist (`api/_lib/cors.ts`).

use axum::http::{HeaderMap, HeaderValue};

const ALLOWED_ORIGINS: &[&str] = &[
    "https://jfxjournal.site",
    "https://www.jfxjournal.site",
    "https://jfx8.vercel.app",
    // Capacitor native shells (Android uses https://localhost)
    "https://localhost",
    "http://localhost",
    "capacitor://localhost",
    "ionic://localhost",
    "http://localhost:5173",
    "http://localhost:3000",
    "http://127.0.0.1:5173",
    "http://127.0.0.1:3000",
];

/// Echo the origin only when allowlisted.
#[must_use]
pub fn resolve_allowed_origin(headers: &HeaderMap) -> Option<String> {
    let origin = headers.get("origin")?.to_str().ok()?;
    ALLOWED_ORIGINS
        .iter()
        .find(|allowed| **allowed == origin)
        .map(|s| (*s).to_string())
}

/// Headers to merge into a response: `Access-Control-Allow-Origin` + `Vary`
/// for allowlisted origins, nothing otherwise (matches TS).
#[must_use]
pub fn cors_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    match resolve_allowed_origin(headers) {
        Some(origin) => {
            vec![
                ("Access-Control-Allow-Origin".to_string(), origin),
                ("Vary".to_string(), "Origin".to_string()),
            ]
        }
        None => Vec::new(),
    }
}

/// Parse a comma list into headers (helper for tests/callers).
#[must_use]
pub fn header_value(value: &str) -> Option<HeaderValue> {
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_echoes_known_origins_only() {
        let mut headers = HeaderMap::new();
        headers.insert("origin", "https://www.jfxjournal.site".parse().unwrap());
        assert_eq!(
            resolve_allowed_origin(&headers).as_deref(),
            Some("https://www.jfxjournal.site")
        );
        assert_eq!(cors_headers(&headers).len(), 2);

        let mut evil = HeaderMap::new();
        evil.insert("origin", "https://evil.example".parse().unwrap());
        assert!(resolve_allowed_origin(&evil).is_none());
        assert!(cors_headers(&evil).is_empty());
        assert!(cors_headers(&HeaderMap::new()).is_empty());
    }
}
