#![forbid(unsafe_code)]
//! `jfx-chart` CLI: render annotated chart PNGs offline with the same code
//! as `POST /api/charts/render`.
//!
//! ```text
//! jfx-chart --spec spec.json --bars bars.json --out chart.png [--explain analysis.json] [--scale 0.01]
//! ```
//!
//! The bars file may be a bare JSON array or a `/api/ctrader/candles`
//! response object with a `bars` array. Spec fields mirror the HTTP body
//! (`symbol`, `timeframe`, `title`, `method`, `auto`, `annotations`,
//! `width`, `height`); bars may also live in the spec's own `bars` field.
//! Detected structure (`auto`) is printed as JSON to stdout.
//! `--explain` writes the explained-analysis JSON (bias, numbered objects
//! with bar-citing reasons, trade or null) to a file. `--scale` multiplies
//! every loaded OHLC price by the factor (fixture-loader use only — e.g.
//! `0.01` to undo the USDJPY 100x scaling bug in captured candle fixtures).

use std::process::ExitCode;

use jfx_chart::{Bar, ChartError, ChartSpec};
use serde_json::Value;

const USAGE: &str = "usage: jfx-chart --spec <spec.json> --bars <bars.json> --out <chart.png> [--explain <analysis.json>] [--scale <factor>]";

fn read_json(path: &str) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("parse {path}: {e}"))
}

fn bars_from_value(value: &Value) -> Result<Vec<Bar>, ChartError> {
    let items: &[Value] = match value {
        Value::Array(items) => items,
        Value::Object(_) => match value
            .get("bars")
            .or_else(|| value.get("candles"))
            .and_then(Value::as_array)
        {
            Some(items) => items,
            None => {
                return Err(ChartError::InvalidSpec(
                    "bars file must be an array or an object with a \"bars\" array".into(),
                ));
            }
        },
        _ => {
            return Err(ChartError::InvalidSpec(
                "bars file must be an array or an object with a \"bars\" array".into(),
            ));
        }
    };
    items.iter().map(Bar::from_json_value).collect()
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut spec_path: Option<String> = None;
    let mut bars_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut explain_path: Option<String> = None;
    let mut scale: Option<f64> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let value = args.get(i + 1).filter(|v| !v.starts_with("--"));
        match flag {
            "--spec" => spec_path = value.cloned(),
            "--bars" => bars_path = value.cloned(),
            "--out" | "-o" => out_path = value.cloned(),
            "--explain" => explain_path = value.cloned(),
            "--scale" => {
                scale = value
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|f| f.is_finite() && *f > 0.0);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown argument '{other}'\n{USAGE}")),
        }
        i += if value.is_some() { 2 } else { 1 };
    }
    let out_path = out_path.ok_or_else(|| format!("--out is required\n{USAGE}"))?;
    let spec_value = match &spec_path {
        Some(path) => read_json(path)?,
        None => Value::Object(serde_json::Map::new()),
    };
    let mut spec = ChartSpec::from_json_value(&spec_value).map_err(|e| e.to_string())?;
    let mut bars: Vec<Bar> = match &bars_path {
        Some(path) => bars_from_value(&read_json(path)?).map_err(|e| e.to_string())?,
        None => spec.bars.clone().unwrap_or_default(),
    };
    if let Some(f) = scale {
        for b in &mut bars {
            b.open *= f;
            b.high *= f;
            b.low *= f;
            b.close *= f;
        }
    }
    if spec.bars.is_none() {
        spec.bars = None;
    }
    let max_count = bars.len();
    let (png, detected, analysis) = jfx_chart::render_with_analysis(&spec, &bars)
        .map_err(|e| format!("{} ({})", e, e.code()))?;
    std::fs::write(&out_path, &png).map_err(|e| format!("write {out_path}: {e}"))?;
    if let Some(path) = &explain_path {
        let text = serde_json::to_string_pretty(&analysis)
            .map_err(|e| format!("serialise analysis: {e}"))?;
        std::fs::write(path, format!("{text}\n"))
            .map_err(|e| format!("write {path}: {e}"))?;
    }
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "out": out_path,
            "bytes": png.len(),
            "bars_used": max_count,
            "method": spec.method.as_str(),
            "detected": detected,
            "analysis": analysis,
        })
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("jfx-chart: {message}");
            ExitCode::from(1)
        }
    }
}
