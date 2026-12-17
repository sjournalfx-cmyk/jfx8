//! End-to-end CLI checks for the `bar_replay` binary.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

#[test]
fn batch_text_summary_matches_fixture() {
    let output = Command::new(env!("CARGO_BIN_EXE_bar_replay"))
        .args(["--bars"])
        .arg(fixture("bars.csv"))
        .args(["--batch", "n,n,b,n,n,n,c,n,s,n,n,c,q", "--summary", "text"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("final_balance=10030.00"));
    assert!(text.contains("trades=2"));
    assert!(text.contains("open=NONE"));
}

#[test]
fn batch_json_summary_is_parseable() {
    let output = Command::new(env!("CARGO_BIN_EXE_bar_replay"))
        .args(["--bars"])
        .arg(fixture("bars.csv"))
        .args(["--batch", "b,c", "--summary", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["trades"].as_array().unwrap().len(), 1);
}

#[test]
fn missing_feed_is_an_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_bar_replay"))
        .args(["--batch", "n"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--bars"));
}
