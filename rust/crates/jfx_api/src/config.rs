//! Environment-only configuration.
//!
//! Variable names mirror exactly what the TypeScript handlers read via
//! `process.env.X`. Every value is `.trim()`ed (a trailing space in
//! `SUPABASE_URL` broke production once) and the Supabase base URL has its
//! trailing slash stripped. No secret has a default; run with
//! `--help`-style diagnostics via [`Config::missing_required`] instead.

use std::env;

/// Runtime configuration loaded from environment variables.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// `SUPABASE_URL` or `VITE_SUPABASE_URL`, trailing `/` stripped.
    pub supabase_url: String,
    /// `SUPABASE_ANON_KEY` or `VITE_SUPABASE_ANON_KEY`.
    pub supabase_anon_key: String,
    /// `SUPABASE_SERVICE_ROLE_KEY`.
    pub supabase_service_role_key: String,
    /// `FINNHUB_API_KEY`.
    pub finnhub_api_key: String,
    /// `FMP_API_KEY`.
    pub fmp_api_key: String,
    /// `NVIDIA_API_KEY`.
    pub nvidia_api_key: String,
    /// `OPENAI_API_KEY`.
    pub openai_api_key: String,
    /// `OPENCODE_ZEN_API_KEY`.
    pub opencode_zen_api_key: String,
    /// `CTRADER_CLIENT_ID`.
    pub ctrader_client_id: String,
    /// `VITE_CTRADER_CLIENT_ID` (public OAuth id fallback for exchange/refresh).
    pub vite_ctrader_client_id: String,
    /// `CTRADER_CLIENT_SECRET`.
    pub ctrader_client_secret: String,
    /// `CTRADER_ALLOWED_REDIRECT_HOSTS` (comma separated extra hosts).
    pub ctrader_allowed_redirect_hosts: String,
    /// `CTRADER_SERVICE_REFRESH_TOKEN` (harvester bootstrap only).
    pub ctrader_service_refresh_token: String,
    /// `CTRADER_SERVICE_ACCOUNT_ID` (harvester service account).
    pub ctrader_service_account_id: String,
    /// `CTRADER_SERVICE_IS_DEMO` (`false` = live; anything else demo).
    pub ctrader_service_is_demo: String,
    /// `CRON_SECRET`.
    pub cron_secret: String,
    /// `HARVEST_SECRET`.
    pub harvest_secret: String,
    /// `HARVEST_TIMEFRAMES` (comma separated, default applied at use site).
    pub harvest_timeframes: String,
    /// `HARVEST_BATCH_SIZE` (numeric string, default applied at use site).
    pub harvest_batch_size: String,
    /// `HOST` bind address (default `0.0.0.0`).
    pub host: String,
    /// `PORT` bind port (default `8080`).
    pub port: String,
}

fn read(name: &str) -> String {
    env::var(name).unwrap_or_default().trim().to_string()
}

fn read_first(names: &[&str]) -> String {
    for name in names {
        let value = read(name);
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
}

impl Config {
    /// Load configuration from the process environment (same names as TS).
    #[must_use]
    pub fn from_env() -> Self {
        let supabase_url = read_first(&["SUPABASE_URL", "VITE_SUPABASE_URL"])
            .trim_end_matches('/')
            .to_string();
        let host = read("HOST");
        let port = read("PORT");
        Self {
            supabase_url,
            supabase_anon_key: read_first(&["SUPABASE_ANON_KEY", "VITE_SUPABASE_ANON_KEY"]),
            supabase_service_role_key: read("SUPABASE_SERVICE_ROLE_KEY"),
            finnhub_api_key: read("FINNHUB_API_KEY"),
            fmp_api_key: read("FMP_API_KEY"),
            nvidia_api_key: read("NVIDIA_API_KEY"),
            openai_api_key: read("OPENAI_API_KEY"),
            opencode_zen_api_key: read("OPENCODE_ZEN_API_KEY"),
            ctrader_client_id: read("CTRADER_CLIENT_ID"),
            vite_ctrader_client_id: read("VITE_CTRADER_CLIENT_ID"),
            ctrader_client_secret: read("CTRADER_CLIENT_SECRET"),
            ctrader_allowed_redirect_hosts: read("CTRADER_ALLOWED_REDIRECT_HOSTS"),
            ctrader_service_refresh_token: read("CTRADER_SERVICE_REFRESH_TOKEN"),
            ctrader_service_account_id: read("CTRADER_SERVICE_ACCOUNT_ID"),
            ctrader_service_is_demo: read("CTRADER_SERVICE_IS_DEMO"),
            cron_secret: read("CRON_SECRET"),
            harvest_secret: read("HARVEST_SECRET"),
            harvest_timeframes: read("HARVEST_TIMEFRAMES"),
            harvest_batch_size: read("HARVEST_BATCH_SIZE"),
            host: if host.is_empty() {
                "0.0.0.0".to_string()
            } else {
                host
            },
            port: if port.is_empty() {
                "8080".to_string()
            } else {
                port
            },
        }
    }

    /// OAuth client id with the `VITE_` fallback (exchange/refresh only —
    /// trade/accounts read `CTRADER_CLIENT_ID` alone, mirrored at call sites).
    #[must_use]
    pub fn oauth_client_id(&self) -> &str {
        if !self.ctrader_client_id.is_empty() {
            &self.ctrader_client_id
        } else {
            &self.vite_ctrader_client_id
        }
    }

    /// `true` when Supabase auth can be attempted (URL + anon key present).
    #[must_use]
    pub fn supabase_configured(&self) -> bool {
        !self.supabase_url.is_empty() && !self.supabase_anon_key.is_empty()
    }

    /// `true` when the service-role key is present (REST/RPC paths).
    #[must_use]
    pub fn service_configured(&self) -> bool {
        !self.supabase_url.is_empty() && !self.supabase_service_role_key.is_empty()
    }

    /// Names of env vars that are empty — for operator diagnostics only.
    #[must_use]
    pub fn missing_required(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.supabase_url.is_empty() {
            missing.push("SUPABASE_URL");
        }
        if self.supabase_anon_key.is_empty() {
            missing.push("SUPABASE_ANON_KEY");
        }
        if self.supabase_service_role_key.is_empty() {
            missing.push("SUPABASE_SERVICE_ROLE_KEY");
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane_and_trimmed() {
        let cfg = Config::default();
        assert!(!cfg.supabase_configured());
        assert!(!cfg.service_configured());
        assert!(cfg.missing_required().contains(&"SUPABASE_URL"));
    }
}
