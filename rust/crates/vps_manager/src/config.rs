//! Environment-only configuration.
//!
//! Variable names mirror exactly what `vps-manager-main.py` reads at import
//! time (`vps-manager-main.py:24-28`):
//!
//! * `SUPABASE_URL` — base of the sync edge function URL
//!   (`{SUPABASE_URL}/functions/v1/sync-trades`); trailing slash kept, like
//!   Python's f-string concat.
//! * `SUPABASE_ANON_KEY` — read but never used (Python parity: the per-user
//!   Supabase JWT is forwarded instead; the anon key is never a credential).
//! * `VPS_API_KEY` — shared `X-API-Key` value; defaults to `change-me`
//!   exactly like Python (insecure shipped default — always set in real
//!   deployments).
//! * `MT5_BRIDGE_URL` — default `http://127.0.0.1:8001`, like Python.
//!
//! `HOST`/`PORT` are additive (the Python app's bind address came from the
//! uvicorn CLI); defaults mirror uvicorn's `127.0.0.1:8000`. Every value is
//! trimmed on read (AGENTS.md §3b trailing-space footgun).

use std::env;

/// Runtime configuration loaded from environment variables.
#[derive(Debug, Clone)]
pub struct Config {
    /// `SUPABASE_URL` (may be empty; sync edge calls will fail at runtime).
    pub supabase_url: String,
    /// `SUPABASE_ANON_KEY` — kept for parity, never sent anywhere.
    pub supabase_anon_key: String,
    /// `VPS_API_KEY` (default `change-me`, like Python).
    pub vps_api_key: String,
    /// `MT5_BRIDGE_URL` (default `http://127.0.0.1:8001`).
    pub mt5_bridge_url: String,
    /// `HOST` bind address (default `127.0.0.1`).
    pub host: String,
    /// `PORT` bind port (default `8000`).
    pub port: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            supabase_url: String::new(),
            supabase_anon_key: String::new(),
            vps_api_key: "change-me".to_string(),
            mt5_bridge_url: "http://127.0.0.1:8001".to_string(),
            host: "127.0.0.1".to_string(),
            port: "8000".to_string(),
        }
    }
}

fn read(name: &str) -> String {
    env::var(name).unwrap_or_default().trim().to_string()
}

fn read_or(name: &str, default: &str) -> String {
    let value = read(name);
    if value.is_empty() {
        default.to_string()
    } else {
        value
    }
}

impl Config {
    /// Load configuration from the process environment (same names as Python).
    ///
    /// `VPS_API_KEY` uses Python semantics: the default applies only when the
    /// variable is *unset*; an explicitly empty value stays empty (and then no
    /// provided key can ever match the non-empty requirement in auth).
    #[must_use]
    pub fn from_env() -> Self {
        let vps_api_key = match env::var("VPS_API_KEY") {
            Ok(value) => value.trim().to_string(),
            Err(_) => "change-me".to_string(),
        };
        Self {
            supabase_url: read("SUPABASE_URL"),
            supabase_anon_key: read("SUPABASE_ANON_KEY"),
            vps_api_key,
            mt5_bridge_url: read_or("MT5_BRIDGE_URL", "http://127.0.0.1:8001"),
            host: read_or("HOST", "127.0.0.1"),
            port: read_or("PORT", "8000"),
        }
    }

    /// Supabase sync edge-function URL, built exactly like Python's f-string:
    /// `f"{SUPABASE_URL}/functions/v1/sync-trades"`.
    #[must_use]
    pub fn sync_edge_function_url(&self) -> String {
        format!("{}/functions/v1/sync-trades", self.supabase_url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_python() {
        let cfg = Config::default();
        assert_eq!(cfg.vps_api_key, "change-me");
        assert_eq!(cfg.mt5_bridge_url, "http://127.0.0.1:8001");
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, "8000");
        assert_eq!(cfg.sync_edge_function_url(), "/functions/v1/sync-trades");
    }

    #[test]
    fn sync_url_concat_preserves_trailing_slash_like_python() {
        let cfg = Config {
            supabase_url: "https://sb.example/".to_string(),
            ..Config::default()
        };
        assert_eq!(
            cfg.sync_edge_function_url(),
            "https://sb.example//functions/v1/sync-trades"
        );
    }
}
