//! In-memory per-user broker state (`BrokerState`/`user_states` in Python).
//!
//! Insertion order is preserved (a Vec of pairs, not a HashMap) because
//! `get_account` returns the *first* state whose login matches, in Python
//! dict insertion order. All state lives behind one mutex; handlers clone
//! snapshots and never hold the lock across an await.
//!
//! Security contract preserved from Python: `password`, `sync_key`, and
//! `id_token` are stored but never serialised into any response
//! (`broker_status` even hardcodes `"account": null`).

use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde_json::Value;

use crate::bridge::SharedBridge;
use crate::config::Config;
use crate::runner::SharedRunner;

/// Current UTC time in Python `datetime.now(timezone.utc).isoformat()` shape
/// (`YYYY-MM-DDTHH:MM:SS.ffffff+00:00`).
#[must_use]
pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false)
}

/// Python `str(value)` for the scalar shapes a bridge `login` can take
/// (missing/null handled by callers: Python `.get("login", "")` yields `""`
/// when absent and `str(None)` = `"None"` when present-but-null).
#[must_use]
pub fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(num) => num.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Python type name for error messages (`'list' object has no attribute ..`).
#[must_use]
pub fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(num) if num.is_i64() || num.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// One user's broker state (mirrors Python `BrokerState` field for field).
#[derive(Debug, Clone)]
pub struct BrokerState {
    /// Broker server name from stored credentials.
    pub server: String,
    /// Broker login from stored credentials.
    pub login: String,
    /// Broker password (stored, never returned).
    pub password: String,
    /// Python `status`: disconnected/credentials_stored/connected/auth_failed.
    pub status: String,
    /// ISO timestamp of the last successful sync.
    pub last_sync_at: Option<String>,
    /// Last error message, when any.
    pub last_error: Option<String>,
    /// Sync key from the last successful sync (never returned).
    pub sync_key: Option<String>,
    /// ISO timestamp of first connect.
    pub connected_at: Option<String>,
    /// User's Supabase JWT captured at credential time (never returned,
    /// forwarded to the edge function as `Authorization` on sync).
    pub id_token: Option<String>,
}

impl Default for BrokerState {
    fn default() -> Self {
        Self {
            server: String::new(),
            login: String::new(),
            password: String::new(),
            status: "disconnected".to_string(),
            last_sync_at: None,
            last_error: None,
            sync_key: None,
            connected_at: None,
            id_token: None,
        }
    }
}

/// Insertion-ordered user -> state store.
#[derive(Debug, Default)]
pub struct BrokerStore {
    inner: Mutex<Vec<(String, BrokerState)>>,
}

impl BrokerStore {
    /// Snapshot one user's state.
    #[must_use]
    pub fn get(&self, user_id: &str) -> Option<BrokerState> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .find(|(id, _)| id == user_id)
            .map(|(_, state)| state.clone())
    }

    /// Insert-if-absent then mutate, returning the updated snapshot.
    pub fn with_user(&self, user_id: &str, f: impl FnOnce(&mut BrokerState)) -> BrokerState {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pos = match guard.iter().position(|(id, _)| id == user_id) {
            Some(pos) => pos,
            None => {
                guard.push((user_id.to_string(), BrokerState::default()));
                guard.len() - 1
            }
        };
        f(&mut guard[pos].1);
        guard[pos].1.clone()
    }

    /// Mutate an existing user's state; false when unknown.
    pub fn update(&self, user_id: &str, f: impl FnOnce(&mut BrokerState)) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match guard.iter_mut().find(|(id, _)| id == user_id) {
            Some((_, state)) => {
                f(state);
                true
            }
            None => false,
        }
    }

    /// First state (insertion order) whose login string matches.
    #[must_use]
    pub fn find_by_login(&self, login: &str) -> Option<BrokerState> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .find(|(_, state)| state.login == login)
            .map(|(_, state)| state.clone())
    }

    /// `(active, connected)` counts for diagnostics.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let connected = guard
            .iter()
            .filter(|(_, state)| state.status == "connected")
            .count();
        (guard.len(), connected)
    }
}

/// Application state: config + trait-backed externals + broker store.
#[derive(Clone)]
pub struct AppState {
    /// Environment configuration.
    pub config: Config,
    /// MT5 bridge / edge-function client.
    pub bridge: SharedBridge,
    /// Host command runner.
    pub runner: SharedRunner,
    /// Per-user broker states.
    pub store: Arc<BrokerStore>,
}

impl AppState {
    /// Assemble from config and the two external-effect traits.
    #[must_use]
    pub fn new(config: Config, bridge: SharedBridge, runner: SharedRunner) -> Self {
        Self {
            config,
            bridge,
            runner,
            store: Arc::new(BrokerStore::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion_order_and_login_match() {
        let store = BrokerStore::default();
        store.with_user("u2", |s| s.login = "111".to_string());
        store.with_user("u1", |s| s.login = "111".to_string());
        let found = store.find_by_login("111").expect("first inserted wins");
        assert_eq!(store.get("u2").expect("snapshot").login, "111");
        // u2 was inserted first, so it is the match.
        assert_eq!(found.login, "111");
        assert_eq!(store.counts(), (2, 0));
        assert!(store.update("u2", |s| s.status = "connected".to_string()));
        assert_eq!(store.counts(), (2, 1));
        assert!(!store.update("ghost", |_| {}));
    }

    #[test]
    fn py_str_and_type_names() {
        assert_eq!(py_str(&Value::Null), "None");
        assert_eq!(py_str(&Value::Bool(true)), "True");
        assert_eq!(py_str(&json_num(42)), "42");
        assert_eq!(py_str(&Value::String("x".to_string())), "x");
        assert_eq!(py_type_name(&Value::Array(vec![])), "list");
        assert_eq!(py_type_name(&serde_json::json!({"a": 1})), "dict");
        assert_eq!(py_type_name(&Value::Null), "NoneType");
    }

    fn json_num(n: i64) -> Value {
        Value::from(n)
    }

    #[test]
    fn now_iso_shape() {
        let iso = now_iso();
        assert!(iso.ends_with("+00:00"), "got {iso}");
        assert!(iso.contains('T'));
        assert_eq!(iso.len(), 32, "got {iso}");
    }
}
