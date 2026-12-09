//! End-to-end CLI checks for the `ff-calendar` binary (offline fixtures only).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("ff-cli-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn scrape_writes_expected_csv() {
    let dir = temp_dir("scrape");
    let csv = dir.join("out.csv");
    let status = Command::new(env!("CARGO_BIN_EXE_ff-calendar"))
        .args(["scrape", "--provider", "saved-html", "--input"])
        .arg(fixture("ff_calendar_sample.html"))
        .args([
            "--start",
            "2024-12-23",
            "--end",
            "2024-12-24",
            "--tz",
            "UTC",
            "--csv",
        ])
        .arg(&csv)
        .status()
        .unwrap();
    assert!(status.success());
    let text = fs::read_to_string(&csv).unwrap();
    assert_eq!(text.lines().count(), 7);
    assert!(text.starts_with("DateTime,Currency,Impact,Event"));
    assert!(text.contains("Consumer Confidence"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn fetch_emits_json_envelope() {
    let dir = temp_dir("fetch");
    let cache = dir.join("cache.json");
    let output = Command::new(env!("CARGO_BIN_EXE_ff-calendar"))
        .args(["fetch", "--input"])
        .arg(fixture("ff_calendar_sample.html"))
        .args([
            "--start",
            "2024-12-23",
            "--end",
            "2024-12-24",
            "--tz",
            "UTC",
            "--cache",
        ])
        .arg(&cache)
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"].as_array().unwrap().len(), 6);
    assert_eq!(value["source"], "ForexFactory");
    assert!(cache.exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn invalid_timezone_is_a_usage_error() {
    let dir = temp_dir("tz");
    let csv = dir.join("out.csv");
    let status = Command::new(env!("CARGO_BIN_EXE_ff-calendar"))
        .args(["scrape", "--provider", "saved-html", "--input"])
        .arg(fixture("ff_calendar_sample.html"))
        .args(["--tz", "Not/AZone", "--csv"])
        .arg(&csv)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
    let _ = fs::remove_dir_all(dir);
}
