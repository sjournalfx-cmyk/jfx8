//! PnL-at-price maths, ported from `lib/trade-calculations.ts`.

use crate::trade::{js_number_str, js_parse_float, to_finite_number, TradeInput};
use serde_json::Value;

/// Forex pip info: JPY-quoted (6+ chars ending JPY) → 0.01 / $6.50 per lot;
/// everything else → 0.0001 / $10 per lot. JS `replace('/', '')` removes
/// only the first slash; mirrored with `replacen`.
fn forex_pip_info(pair: &str) -> (f64, f64) {
    let sym: String = pair.to_uppercase().replacen('/', "", 1).chars().collect();
    if sym.len() >= 6 && sym.ends_with("JPY") {
        (0.01, 6.5)
    } else {
        (0.0001, 10.0)
    }
}

/// `getPipSize(assetType?, pair?)`.
pub fn get_pip_size(asset_type: Option<&str>, pair: Option<&str>) -> f64 {
    let sym: String = pair
        .unwrap_or("")
        .to_uppercase()
        .replacen('/', "", 1)
        .replacen('_', "", 1)
        .chars()
        .collect();
    let at = asset_type.unwrap_or("");
    let is_forex = at == "Forex"
        || (at.is_empty() && sym.len() == 6 && sym.bytes().all(|b| b.is_ascii_uppercase()));
    if is_forex {
        return forex_pip_info(&sym).0;
    }
    if at == "Commodities" {
        if sym.contains("XAU") || sym.contains("GOLD") {
            return 0.1f64;
        }
        return 0.01f64;
    }
    1.0
}

fn contract_multiplier(asset_type: &str, pair: &str) -> f64 {
    if asset_type == "Commodities" {
        let sym: String = pair
            .to_uppercase()
            .replacen('/', "", 1)
            .replacen('_', "", 1);
        if sym.contains("XAU") || sym.contains("GOLD") {
            return 100.0;
        }
        if sym.contains("XAG") || sym.contains("SILVER") {
            return 5000.0;
        }
        if sym.contains("WTI")
            || sym.contains("USOIL")
            || sym.contains("OIL")
            || sym.contains("BRENT")
            || sym.contains("UKOIL")
        {
            return 1000.0;
        }
        if sym.contains("NG") || sym.contains("NGAS") || sym.contains("NATGAS") {
            return 10000.0;
        }
        return 1.0;
    }
    1.0
}

fn directional_pnl(trade: &TradeInput, exit: f64) -> f64 {
    let entry_price = to_finite_number(trade.entry_price, f64::NAN);
    let lots = to_finite_number(trade.lots, 0.0);
    if !entry_price.is_finite() || lots == 0.0 || trade.asset_type.is_empty() {
        return 0.0;
    }
    let diff = if trade.direction == "Long" {
        exit - entry_price
    } else {
        entry_price - exit
    };
    if trade.asset_type == "Forex" {
        let (pip_size, pip_value) = forex_pip_info(&trade.pair);
        (diff / pip_size) * pip_value * lots
    } else {
        let multiplier = if to_finite_number(trade.contract_size.unwrap_or(f64::NAN), 0.0) > 0.0 {
            to_finite_number(trade.contract_size.unwrap_or(f64::NAN), 1.0)
        } else {
            contract_multiplier(&trade.asset_type, &trade.pair)
        };
        diff * multiplier * lots
    }
}

/// Resolution order of `resolveExitPrice`: explicit finite exitPrice, else
/// take-profit on Win, stop-loss on Loss, else entry price.
fn resolve_exit_price(trade: &TradeInput) -> f64 {
    if let Some(exit) = trade.exit_price {
        if exit.is_finite() {
            return exit;
        }
    }
    if trade.result == "Win" {
        return to_finite_number(trade.take_profit, to_finite_number(trade.entry_price, 0.0));
    }
    if trade.result == "Loss" {
        return to_finite_number(trade.stop_loss, to_finite_number(trade.entry_price, 0.0));
    }
    to_finite_number(trade.entry_price, 0.0)
}

/// `calculatePnL(trade)`.
pub fn calculate_pnl(trade: &TradeInput) -> f64 {
    directional_pnl(trade, resolve_exit_price(trade))
}

/// `calculatePnLAtPrice(trade, exitPrice)`.
pub fn calculate_pnl_at_price(trade: &TradeInput, exit_price: f64) -> f64 {
    directional_pnl(trade, exit_price)
}

/// Result of `calculateRiskReward`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiskReward {
    pub risk: f64,
    pub reward: f64,
    pub rr: f64,
}

fn js_to_fixed_2(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.2}").parse::<f64>().unwrap_or(f64::NAN)
}

/// `calculateRiskReward(formData)`: fields are `parseFloat`-ed (prefix
/// parse, strings welcome). Guard is JS truthiness: `entry && sl && (tp ||
/// exit)` — NaN and 0 are falsy. `rr` is `parseFloat(rrRatio.toFixed(2))`.
pub fn calculate_risk_reward(form: &Value) -> RiskReward {
    let get = |key: &str| -> f64 {
        // JS parseFloat(x) stringifies x first: numbers keep their value,
        // strings keep their numeric prefix, booleans/null become NaN.
        match form.get(key) {
            Some(Value::String(s)) => js_parse_float(s),
            Some(v) => js_parse_float(&v.to_string()),
            None => f64::NAN,
        }
    };
    let entry = get("entryPrice");
    let sl = get("stopLoss");
    let tp = get("takeProfit");
    let exit = get("exitPrice");
    let lots = {
        let l = get("lots");
        if l == 0.0 || l.is_nan() {
            0.0
        } else {
            l
        }
    };
    let truthy = |x: f64| x != 0.0 && !x.is_nan();
    if !(truthy(entry) && truthy(sl) && (truthy(tp) || truthy(exit))) {
        return RiskReward {
            risk: 0.0,
            reward: 0.0,
            rr: 0.0,
        };
    }
    let target_exit = if truthy(exit) { exit } else { tp };
    let risk_dist = (entry - sl).abs();
    let reward_dist = (target_exit - entry).abs();
    let rr_ratio = if risk_dist > 0.0 {
        reward_dist / risk_dist
    } else {
        0.0
    };
    let mut base: TradeInput = serde_json::from_value(form.clone()).unwrap_or_default();
    base.entry_price = entry;
    base.lots = lots;
    let mut loss_trade = base.clone();
    loss_trade.stop_loss = sl;
    loss_trade.result = "Loss".into();
    let risk_pnl = calculate_pnl_at_price(&loss_trade, sl);
    base.take_profit = target_exit;
    base.result = "Win".into();
    let reward_pnl = calculate_pnl_at_price(&base, target_exit);
    RiskReward {
        risk: risk_pnl.abs(),
        reward: reward_pnl.abs(),
        rr: js_to_fixed_2(rr_ratio),
    }
}

/// `getSessionFromTime(time)`: hour-bucket labels with `'London Session'`
/// fallbacks for non-finite or out-of-range hours. The first `:` segment
/// is converted with JS `Number(...)` (`""`→0, `"9am"`→NaN).
pub fn get_session_from_time(time: &str) -> &'static str {
    let first = time.split(':').next().unwrap_or("");
    let hour = js_number_str(first);
    if !hour.is_finite() {
        return "London Session";
    }
    if (0.0..9.0).contains(&hour) {
        "Asian Session"
    } else if (9.0..15.0).contains(&hour) {
        "London Session"
    } else if (15.0..18.0).contains(&hour) {
        "London/NY Overlap"
    } else if (18.0..24.0).contains(&hour) {
        "New York Session"
    } else {
        "London Session"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fx() -> TradeInput {
        serde_json::from_value(json!({
            "pair":"EURUSD","assetType":"Forex","direction":"Long",
            "entryPrice":1.1000,"stopLoss":1.0900,"takeProfit":1.1200,"lots":1.0
        }))
        .unwrap()
    }

    #[test]
    fn pip_sizes_match_ts_rules() {
        assert_eq!(get_pip_size(Some("Forex"), Some("USDJPY")), 0.01);
        assert_eq!(get_pip_size(Some("Forex"), Some("EUR/USD")), 0.0001);
        assert_eq!(get_pip_size(None, Some("EURUSD")), 0.0001);
        assert_eq!(get_pip_size(None, Some("US30")), 1.0);
        assert_eq!(get_pip_size(Some("Commodities"), Some("XAUUSD")), 0.1);
        assert_eq!(get_pip_size(Some("Commodities"), Some("WTI")), 0.01);
        assert_eq!(get_pip_size(Some("Indices"), Some("US30")), 1.0);
    }

    #[test]
    fn pnl_at_price_forex_and_gold() {
        let t = fx();
        // 100 pips * $10 * 1 lot = 1000
        assert!((calculate_pnl_at_price(&t, 1.1100) - 1000.0).abs() < 1e-9);
        let gold: TradeInput = serde_json::from_value(json!({
            "pair":"XAUUSD","assetType":"Commodities","direction":"Short",
            "entryPrice":2300.0,"lots":0.5
        }))
        .unwrap();
        // short: (2300-2290)*100*0.5 = 500
        assert!((calculate_pnl_at_price(&gold, 2290.0) - 500.0).abs() < 1e-9);
    }

    #[test]
    fn session_labels_and_fallbacks() {
        assert_eq!(get_session_from_time("03:15"), "Asian Session");
        assert_eq!(get_session_from_time("10:00"), "London Session");
        assert_eq!(get_session_from_time("16:00"), "London/NY Overlap");
        assert_eq!(get_session_from_time("20:00"), "New York Session");
        assert_eq!(get_session_from_time("25:00"), "London Session");
        assert_eq!(get_session_from_time("xx:00"), "London Session");
        assert_eq!(get_session_from_time(""), "Asian Session"); // Number("")===0
    }

    #[test]
    fn risk_reward_basic_and_guards() {
        let rr = calculate_risk_reward(&json!({
            "assetType":"Forex","pair":"EURUSD","direction":"Long",
            "entryPrice":"1.1000","stopLoss":"1.0900","takeProfit":"1.1200","lots":"1"
        }));
        assert!((rr.risk - 1000.0).abs() < 1e-9);
        assert!((rr.reward - 2000.0).abs() < 1e-9);
        assert_eq!(rr.rr, 2.0);
        let none = calculate_risk_reward(&json!({"entryPrice":0,"stopLoss":1,"takeProfit":2}));
        assert_eq!(none.rr, 0.0);
    }
}
