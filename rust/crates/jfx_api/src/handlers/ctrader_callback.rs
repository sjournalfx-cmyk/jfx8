//! `/api/ctrader/callback` (`api/ctrader/callback.ts`).
//!
//! cTrader ID redirects back here after the user authorises. The SPA
//! root intercepts `?code=` and calls `/api/ctrader/exchange`; native
//! (`jfx-native*` state) requests deep-link into the Capacitor shell
//! instead. No auth, no CORS — a bare 302, exactly like the TS handler.

use axum::http::{header::LOCATION, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use crate::handlers::{parse_query, percent_encode, query_get};

const NATIVE_STATE: &str = "jfx-native";
const NATIVE_DEEP_LINK: &str = "site.jfxjournal.app://ctrader";

/// Forward the OAuth `code`/`state` to the SPA (web) or deep link (native).
pub async fn ctrader_callback(uri: Uri) -> Response {
    let query = parse_query(uri.query().unwrap_or_default());
    let code = query_get(&query, "code").filter(|value| !value.is_empty());
    let state = query_get(&query, "state").filter(|value| !value.is_empty());
    let is_native = state.is_some_and(|s| s == NATIVE_STATE || s.starts_with(NATIVE_STATE));

    let location = match (is_native, code) {
        (true, Some(code)) => format!(
            "{NATIVE_DEEP_LINK}?code={}&state={}",
            percent_encode(code),
            percent_encode(state.unwrap_or_default())
        ),
        (_, Some(code)) => match state {
            Some(state) => {
                format!(
                    "/?code={}&state={}",
                    percent_encode(code),
                    percent_encode(state)
                )
            }
            None => format!("/?code={}", percent_encode(code)),
        },
        (_, None) => "/".to_string(),
    };

    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(value) = location.parse() {
        resp.headers_mut().insert(LOCATION, value);
    }
    resp
}
