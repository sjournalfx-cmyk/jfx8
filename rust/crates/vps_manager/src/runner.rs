//! Host command execution behind a trait, with an exact argv whitelist.
//!
//! Python's `run_cmd` (`vps-manager-main.py:114-119`) runs fixed argv lists
//! via `subprocess.run(..., timeout=10)` (no shell) and returns the stripped
//! stdout, or `"error: {e}"` on any failure. The Rust runner preserves that
//! contract but validates **every** argv against a whitelist before spawning
//! anything: only these exact forms may ever execute —
//!
//! * `pgrep -f terminal64.exe`
//! * `pgrep -f wine.*terminal64`
//! * `uptime -p`
//! * `free -m`
//!
//! Anything else (unknown program, extra arguments, shell metacharacters in
//! a pattern, absolute paths) is rejected and reported in the same
//! `"error: ..."` string shape, so handlers behave exactly as they do when
//! Python's subprocess fails. No shell is involved anywhere
//! (`tokio::process::Command` with an argv vector).

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;

/// The two pgrep patterns Python uses (fixed strings, never user input).
pub const PGREP_PATTERNS: [&str; 2] = ["terminal64.exe", "wine.*terminal64"];

/// Validate an argv vector against the exact-command whitelist.
///
/// ```
/// use vps_manager::runner::validate_argv;
/// assert!(validate_argv(&["uptime", "-p"]).is_ok());
/// assert!(validate_argv(&["pgrep", "-f", "wine.*terminal64"]).is_ok());
/// assert!(validate_argv(&["pgrep", "-f", "x; rm -rf /"]).is_err());
/// assert!(validate_argv(&["rm", "-rf", "/"]).is_err());
/// assert!(validate_argv(&["/bin/uptime", "-p"]).is_err());
/// assert!(validate_argv(&["free", "-m", "extra"]).is_err());
/// ```
pub fn validate_argv(argv: &[&str]) -> Result<(), String> {
    if argv.is_empty() {
        return Err("empty command".to_string());
    }
    if argv.iter().any(|arg| arg.contains('\0')) {
        return Err(format!("NUL byte in command arguments: {argv:?}"));
    }
    let ok = match argv {
        ["pgrep", "-f", pattern] => PGREP_PATTERNS.contains(pattern),
        ["uptime", "-p"] => true,
        ["free", "-m"] => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("command not allowlisted: {argv:?}"))
    }
}

fn python_argv_repr(argv: &[&str]) -> String {
    let parts: Vec<String> = argv.iter().map(|arg| format!("'{arg}'")).collect();
    format!("[{}]", parts.join(", "))
}

/// Runs whitelisted host commands; returns stripped stdout or `"error: .."`.
#[async_trait]
pub trait CommandRunner: Send + Sync {
    /// Execute `argv` (validated against the whitelist) with a 10s timeout.
    async fn run(&self, argv: &[&str]) -> String;
}

/// Shared runner handle stored in app state.
pub type SharedRunner = std::sync::Arc<dyn CommandRunner>;

/// Production runner: `tokio::process::Command`, no shell, 10s timeout.
pub struct SystemCommandRunner;

impl SystemCommandRunner {
    /// Create the production runner.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Default for SystemCommandRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CommandRunner for SystemCommandRunner {
    async fn run(&self, argv: &[&str]) -> String {
        if let Err(err) = validate_argv(argv) {
            return format!("error: {err}");
        }
        let mut command = tokio::process::Command::new(argv[0]);
        command.args(&argv[1..]).stdin(Stdio::null());
        let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await;
        match output {
            Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
            Ok(Err(err)) => format!("error: {err}"),
            Err(_) => format!(
                "error: Command {} timed out after 10 seconds",
                python_argv_repr(argv)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_accepts_exact_python_commands() {
        assert!(validate_argv(&["pgrep", "-f", "terminal64.exe"]).is_ok());
        assert!(validate_argv(&["pgrep", "-f", "wine.*terminal64"]).is_ok());
        assert!(validate_argv(&["uptime", "-p"]).is_ok());
        assert!(validate_argv(&["free", "-m"]).is_ok());
    }

    #[test]
    fn whitelist_rejects_injection_and_drift() {
        let rejected: Vec<Vec<&str>> = vec![
            vec![],
            vec!["pgrep"],
            vec!["pgrep", "-f"],
            vec!["pgrep", "-f", "terminal64.exe", "extra"],
            vec!["pgrep", "-f", "terminal64.exe; reboot"],
            vec!["pgrep", "-f", "$(reboot)"],
            vec!["pgrep", "-f", "wine.*terminal64\nreboot"],
            vec!["sh", "-c", "uptime -p"],
            vec!["bash", "-c", "free -m"],
            vec!["/usr/bin/uptime", "-p"],
            vec!["uptime"],
            vec!["uptime", "-p", "--pretty"],
            vec!["free"],
            vec!["free", "-m", "-h"],
            vec!["cat", "/etc/passwd"],
        ];
        for argv in rejected {
            assert!(validate_argv(&argv).is_err(), "should reject: {argv:?}");
        }
    }
}
