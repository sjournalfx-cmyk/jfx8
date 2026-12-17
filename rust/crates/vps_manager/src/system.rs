//! Host diagnostics: process checks and system info via the
//! [`CommandRunner`] trait (`check_mt5_process`, `check_bridge_health`,
//! `get_system_info` in Python).
//!
//! Preserved Python quirks, for byte parity:
//! * a pgrep output containing the substring `"error"` anywhere is treated
//!   as "not running" (the `run_cmd` failure string);
//! * a non-numeric pid line raises the plain-text 500 (Python `int()`);
//! * the `free -m` parse guards `len >= 3` but reads column 4, so an
//!   exactly-3-column memory line is also the plain-text 500.

use serde_json::{Map, Value};

use crate::bridge::SharedBridge;
use crate::error::ApiError;
use crate::runner::{SharedRunner, PGREP_PATTERNS};

/// MT5 terminal process presence.
#[derive(Debug, Clone, PartialEq)]
pub struct Mt5Proc {
    /// Whether a matching process was found.
    pub running: bool,
    /// First pid when running.
    pub pid: Option<i64>,
}

impl Mt5Proc {
    /// Render as the Python dict.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("running".to_string(), Value::Bool(self.running));
        map.insert("pid".to_string(), self.pid.map_or(Value::Null, Value::from));
        Value::Object(map)
    }
}

fn parse_pid_line(output: &str) -> Result<Option<i64>, ApiError> {
    if output.is_empty() || output.contains("error") {
        return Ok(None);
    }
    let first = output.lines().next().unwrap_or("").trim();
    first
        .parse::<i64>()
        .map(Some)
        .map_err(|_| ApiError::plain_server_error())
}

/// Check for terminal64.exe processes (both pgrep patterns, in order).
pub async fn check_mt5_process(runner: &SharedRunner) -> Result<Mt5Proc, ApiError> {
    for pattern in PGREP_PATTERNS {
        let output = runner.run(&["pgrep", "-f", pattern]).await;
        if let Some(pid) = parse_pid_line(&output)? {
            return Ok(Mt5Proc {
                running: true,
                pid: Some(pid),
            });
        }
    }
    Ok(Mt5Proc {
        running: false,
        pid: None,
    })
}

/// Bridge reachability probe for diagnostics/status.
pub async fn check_bridge_health(bridge: &SharedBridge) -> Value {
    bridge.bridge_health().await.to_value()
}

/// `uptime -p` + parsed `free -m` second line (string values, like Python).
pub async fn get_system_info(runner: &SharedRunner) -> Result<Value, ApiError> {
    let uptime = runner.run(&["uptime", "-p"]).await;
    let mem = runner.run(&["free", "-m"]).await;
    let mut mem_info = Map::new();
    let lines: Vec<&str> = mem.lines().collect();
    if lines.len() > 1 {
        let parts: Vec<&str> = lines[1].split_whitespace().collect();
        if parts.len() == 3 {
            // Python bug (`vps-manager-main.py:144-145`): guard is >= 3 but
            // parts[3] is read -> IndexError -> plain 500. Preserved.
            return Err(ApiError::plain_server_error());
        }
        if parts.len() >= 4 {
            mem_info.insert("total_mb".to_string(), Value::String(parts[1].to_string()));
            mem_info.insert("used_mb".to_string(), Value::String(parts[2].to_string()));
            mem_info.insert("free_mb".to_string(), Value::String(parts[3].to_string()));
        }
    }
    let mut map = Map::new();
    map.insert("uptime".to_string(), Value::String(uptime));
    map.insert("memory".to_string(), Value::Object(mem_info));
    Ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockRunner;

    #[tokio::test]
    async fn proc_check_paths() {
        let runner = MockRunner::new();
        let runner: SharedRunner = std::sync::Arc::new(runner);
        let proc = check_mt5_process(&runner).await.expect("ok");
        assert_eq!(
            proc,
            Mt5Proc {
                running: true,
                pid: Some(4242)
            }
        );

        let empty = MockRunner::empty_with(vec![
            (vec!["pgrep"], ""),
            (vec!["uptime"], "x"),
            (vec!["free"], ""),
        ]);
        let runner2: SharedRunner = std::sync::Arc::new(empty);
        let proc2 = check_mt5_process(&runner2).await.expect("ok");
        assert_eq!(
            proc2,
            Mt5Proc {
                running: false,
                pid: None
            }
        );

        let bad = MockRunner::empty_with(vec![
            (vec!["pgrep"], "not-a-pid"),
            (vec!["uptime"], "x"),
            (vec!["free"], ""),
        ]);
        let runner3: SharedRunner = std::sync::Arc::new(bad);
        assert!(check_mt5_process(&runner3).await.is_err());
    }

    #[tokio::test]
    async fn system_info_parsing_and_preserved_bug() {
        let runner: SharedRunner = std::sync::Arc::new(MockRunner::new());
        let info = get_system_info(&runner).await.expect("ok");
        assert_eq!(info["uptime"], "up 3 days");
        assert_eq!(info["memory"]["total_mb"], "8062");
        assert_eq!(info["memory"]["used_mb"], "1234");
        assert_eq!(info["memory"]["free_mb"], "5000");

        let three_col = MockRunner::empty_with(vec![
            (vec!["pgrep"], ""),
            (vec!["uptime"], "up 1 day"),
            (vec!["free"], "total used free\nMem: 8062 1234"),
        ]);
        let runner2: SharedRunner = std::sync::Arc::new(three_col);
        assert!(get_system_info(&runner2).await.is_err());
    }
}
