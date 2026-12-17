//! Recording mocks for the bridge and the command runner.
//!
//! Every test uses these: no test ever touches the network, spawns a
//! process, or reaches a real MT5 bridge. The default scripts mirror the
//! parity fixtures in `rust/parity_vps.sh` (Python harness uses the
//! identical canned replies), so the same requests can be driven against
//! both implementations.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::bridge::{BridgeClient, BridgeError, BridgeHealth};
use crate::runner::{validate_argv, CommandRunner};

/// Default canned bridge reply for a path (the parity fixture script).
pub fn default_bridge_reply(
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, BridgeError> {
    match path {
        "/health" => Ok(json!({ "bridge_ok": true })),
        "/account" => Ok(json!({
            "login": 12345,
            "server": "Broker-Demo",
            "name": "Tester",
            "company": "BrokerCo",
            "balance": 999.5
        })),
        "/positions" => Ok(json!({
            "positions": [{ "ticket": 7, "symbol": "EURUSD" }]
        })),
        "/history/all" => Ok(json!([{ "ticket": 1, "symbol": "EURUSD" }])),
        "/order" | "/close" => Ok(json!({
            "proxied": path,
            "body": body.cloned().unwrap_or(Value::Null)
        })),
        _ if path.starts_with("/history/")
            || path.starts_with("/rates/")
            || path.starts_with("/tick/") =>
        {
            let _ = method;
            Ok(json!({ "proxied": path }))
        }
        _ => Err(BridgeError::Http {
            status: 404,
            body: format!("mock bridge: no route for {path}"),
        }),
    }
}

/// Scriptable, recording [`BridgeClient`] mock.
#[derive(Debug)]
pub struct MockBridge {
    replies: Mutex<HashMap<String, Result<Value, BridgeError>>>,
    /// Every `(method, path, body)` proxy call, in order.
    pub proxy_calls: Mutex<Vec<(String, String, Option<Value>)>>,
    /// Scripted health result.
    pub health: Mutex<BridgeHealth>,
    /// Scripted edge-function HTTP status.
    pub edge_status: Mutex<u16>,
    /// When set, the edge POST fails with this transport-error text.
    pub edge_error: Mutex<Option<String>>,
    /// Every `(payload, sync_key, id_token)` edge POST, in order.
    pub edge_calls: Mutex<Vec<(Value, String, Option<String>)>>,
}

impl Default for MockBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBridge {
    /// Mock with the default parity script (health reachable, edge 200).
    #[must_use]
    pub fn new() -> Self {
        Self {
            replies: Mutex::new(HashMap::new()),
            proxy_calls: Mutex::new(Vec::new()),
            health: Mutex::new(BridgeHealth {
                reachable: true,
                status_code: Some(200),
                error: None,
            }),
            edge_status: Mutex::new(200),
            edge_error: Mutex::new(None),
            edge_calls: Mutex::new(Vec::new()),
        }
    }

    /// Override the reply for one exact path(+query).
    pub fn set_reply(&self, path: &str, reply: Result<Value, BridgeError>) {
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), reply);
    }

    /// Override the health probe result.
    pub fn set_health(&self, health: BridgeHealth) {
        *self.health.lock().unwrap_or_else(|e| e.into_inner()) = health;
    }

    /// Override the edge-function status / transport failure.
    pub fn set_edge(&self, status: u16, error: Option<String>) {
        *self.edge_status.lock().unwrap_or_else(|e| e.into_inner()) = status;
        *self.edge_error.lock().unwrap_or_else(|e| e.into_inner()) = error;
    }
}

impl MockBridge {
    fn lock_replies(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, Result<Value, BridgeError>>> {
        self.replies.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[async_trait]
impl BridgeClient for MockBridge {
    async fn proxy(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BridgeError> {
        self.proxy_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((method.to_string(), path.to_string(), body.cloned()));
        if let Some(reply) = self.lock_replies().get(path) {
            return reply.clone();
        }
        default_bridge_reply(method, path, body)
    }

    async fn bridge_health(&self) -> BridgeHealth {
        self.health
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    async fn post_edge(
        &self,
        payload: &Value,
        sync_key: &str,
        id_token: Option<&str>,
    ) -> Result<u16, String> {
        self.edge_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((
                payload.clone(),
                sync_key.to_string(),
                id_token.map(str::to_string),
            ));
        if let Some(error) = self
            .edge_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Err(error);
        }
        Ok(*self.edge_status.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Recording [`CommandRunner`] mock keyed by argv prefix.
#[derive(Debug)]
pub struct MockRunner {
    outputs: Vec<(Vec<String>, String)>,
    /// Every argv attempted, in order.
    pub calls: Mutex<Vec<Vec<String>>>,
}

impl MockRunner {
    /// Mock preloaded with the parity-fixture outputs.
    #[must_use]
    pub fn new() -> Self {
        Self::empty_with(vec![
            (vec!["pgrep"], "4242"),
            (vec!["uptime"], "up 3 days"),
            (
                vec!["free"],
                "               total        used        free\nMem:            8062        1234        5000",
            ),
        ])
    }

    /// Mock with explicit `(argv_prefix, stdout)` entries (first match wins).
    #[must_use]
    pub fn empty_with(entries: Vec<(Vec<&str>, &str)>) -> Self {
        Self {
            outputs: entries
                .into_iter()
                .map(|(prefix, out)| {
                    (
                        prefix.into_iter().map(ToString::to_string).collect(),
                        out.to_string(),
                    )
                })
                .collect(),
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Add or replace the output for an exact argv.
    pub fn set_output(&mut self, argv: &[&str], stdout: &str) {
        let key: Vec<String> = argv.iter().map(ToString::to_string).collect();
        if let Some((_, out)) = self.outputs.iter_mut().find(|(prefix, _)| *prefix == key) {
            *out = stdout.to_string();
        } else {
            self.outputs.insert(0, (key, stdout.to_string()));
        }
    }
}

impl Default for MockRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CommandRunner for MockRunner {
    async fn run(&self, argv: &[&str]) -> String {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(argv.iter().map(ToString::to_string).collect());
        if let Err(err) = validate_argv(argv) {
            return format!("error: {err}");
        }
        for (prefix, out) in &self.outputs {
            if argv.len() >= prefix.len() && argv[..prefix.len()] == prefix[..] {
                return out.clone();
            }
        }
        format!("error: mock runner: no canned output for {argv:?}")
    }
}
