//! `wasm-bindgen` JSON adapters over the pure API.
//!
//! Inputs are JSON strings (arrays of trade objects with the TS field
//! names); outputs are JSON strings. Non-finite floats appear as the
//! sentinel strings documented in the crate root; the TS wrapper at
//! `rust/wasm/jfxStats.ts` revives them to real JS numbers.

use crate::pnl;
use crate::session;
use crate::stats;
use crate::summary;
use crate::trade::TradeInput;
use serde::Serialize;
use wasm_bindgen::prelude::*;

fn parse_trades(json: &str) -> Result<Vec<TradeInput>, JsValue> {
    serde_json::from_str(json)
        .map_err(|e| JsValue::from_str(&format!("jfx_stats: invalid trades JSON: {e}")))
}

fn parse_one(json: &str) -> Result<TradeInput, JsValue> {
    serde_json::from_str(json)
        .map_err(|e| JsValue::from_str(&format!("jfx_stats: invalid trade JSON: {e}")))
}

fn to_json<T: Serialize>(value: &T) -> Result<String, JsValue> {
    serde_json::to_string(value)
        .map_err(|e| JsValue::from_str(&format!("jfx_stats: serialize failed: {e}")))
}

/// `calculateStats(trades)` → TS-identical stats object as JSON.
#[wasm_bindgen]
pub fn calculate_stats_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&stats::calculate_stats(&trades))
}

/// `calculatePnL(trade)`.
#[wasm_bindgen]
pub fn calculate_pnl_json(trade_json: &str) -> Result<f64, JsValue> {
    Ok(pnl::calculate_pnl(&parse_one(trade_json)?))
}

/// `calculatePnLAtPrice(trade, exitPrice)`.
#[wasm_bindgen]
pub fn calculate_pnl_at_price_json(trade_json: &str, exit_price: f64) -> Result<f64, JsValue> {
    Ok(pnl::calculate_pnl_at_price(
        &parse_one(trade_json)?,
        exit_price,
    ))
}

/// `calculateRiskReward(formData)` → `{risk, reward, rr}` JSON.
#[wasm_bindgen]
pub fn calculate_risk_reward_json(form_json: &str) -> Result<String, JsValue> {
    let form: serde_json::Value = serde_json::from_str(form_json)
        .map_err(|e| JsValue::from_str(&format!("jfx_stats: invalid form JSON: {e}")))?;
    let rr = pnl::calculate_risk_reward(&form);
    to_json(&serde_json::json!({
        "risk": crate::ser_f64(rr.risk),
        "reward": crate::ser_f64(rr.reward),
        "rr": crate::ser_f64(rr.rr),
    }))
}

/// `getPipSize(assetType?, pair?)`.
#[wasm_bindgen]
pub fn get_pip_size(asset_type: Option<String>, pair: Option<String>) -> f64 {
    pnl::get_pip_size(asset_type.as_deref(), pair.as_deref())
}

/// `getSessionFromTime(time)` — trade-calculations labels.
#[wasm_bindgen]
pub fn get_session_from_time(time: &str) -> String {
    pnl::get_session_from_time(time).to_string()
}

/// Dashboard quick summary (all-trades denominator, PF string cap).
#[wasm_bindgen]
pub fn dashboard_summary_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&summary::dashboard_summary(&trades))
}

/// Dashboard current streak, or the JSON literal `null`.
#[wasm_bindgen]
pub fn current_streak_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&summary::current_streak(&trades))
}

/// Dashboard equity curve (starts at 0).
#[wasm_bindgen]
pub fn equity_curve_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&summary::equity_curve(&trades))
}

/// %-drawdown series from a starting balance.
#[wasm_bindgen]
pub fn drawdown_series_pct_json(
    trades_json: &str,
    starting_balance: f64,
) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&summary::drawdown_series_pct(&trades, starting_balance))
}

/// Momentum streaks (setupId-grouped).
#[wasm_bindgen]
pub fn momentum_streaks_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&summary::momentum_streaks(&trades))
}

/// Fixed four-bucket session breakdown.
#[wasm_bindgen]
pub fn session_breakdown_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&session::session_breakdown(&trades))
}

/// Hourly breakdown rows (hours with trades).
#[wasm_bindgen]
pub fn hourly_breakdown_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&session::hourly_breakdown(&trades))
}

/// Hourly ranking rows (count ≥ 3, best first).
#[wasm_bindgen]
pub fn hourly_ranking_json(trades_json: &str) -> Result<String, JsValue> {
    let trades = parse_trades(trades_json)?;
    to_json(&session::hourly_ranking(&trades))
}

/// `getSastHourFromTrade` (default SAST) as a nullable number JSON string:
/// `"null"` or the hour.
#[wasm_bindgen]
pub fn sast_hour_from_trade_json(trade_json: &str) -> Result<String, JsValue> {
    let trade = parse_one(trade_json)?;
    to_json(&session::sast_hour_from_trade(&trade))
}
