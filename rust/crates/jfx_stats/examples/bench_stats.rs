#![forbid(unsafe_code)]
//! Deterministic 10k-trade benchmark harness for `calculate_stats`.
//! Prints wall-clock ms (best of 5 in-process reps) and a checksum.

use jfx_stats::{calculate_stats, TradeInput};
use std::time::Instant;

fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state >> 11
}

fn make_trades(n: usize) -> Vec<TradeInput> {
    let pairs = ["EURUSD", "GBPUSD", "USDJPY", "XAUUSD", "US30", "BTCUSD"];
    let results = ["Win", "Loss", "BE"];
    let mut s: u64 = 0x1234_5678_9abc_def0;
    (0..n)
        .map(|i| {
            let r = lcg(&mut s);
            let day = 1 + (i % 28);
            let hour = (r % 24) as u32;
            let minute = ((r >> 8) % 60) as u32;
            let pnl = ((r % 200_000) as f64 - 100_000.0) / 100.0;
            TradeInput {
                pair: pairs[(r as usize) % pairs.len()].to_string(),
                asset_type: match pairs[(r as usize) % pairs.len()] {
                    "XAUUSD" => "Commodities".to_string(),
                    "US30" => "Indices".to_string(),
                    "BTCUSD" => "Crypto".to_string(),
                    _ => "Forex".to_string(),
                },
                date: format!("2026-{:02}-{:02}", 1 + (i / 28) % 12, day),
                time: format!("{hour:02}:{minute:02}"),
                session: "London".to_string(),
                direction: if r % 2 == 0 { "Long" } else { "Short" }.to_string(),
                entry_price: 1.1,
                exit_price: None,
                stop_loss: 1.09,
                take_profit: 1.12,
                lots: 1.0,
                contract_size: None,
                result: results[(r as usize) % 3].to_string(),
                pnl,
                commissions: Some(2.5),
                fees: None,
                swap: Some(-0.75),
                rr: 2.0,
                open_time: Some(format!(
                    "2026-{:02}-{:02}T{:02}:{:02}:00Z",
                    1 + (i / 28) % 12,
                    day,
                    hour,
                    minute
                )),
                close_time: Some(format!(
                    "2026-{:02}-{:02}T{:02}:{:02}:00Z",
                    1 + (i / 28) % 12,
                    day,
                    hour,
                    minute
                )),
                setup_id: None,
            }
        })
        .collect()
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(10_000);
    let trades = make_trades(n);
    // Warm-up + checksum.
    let first = calculate_stats(&trades);
    let mut best = f64::INFINITY;
    for _ in 0..5 {
        let start = Instant::now();
        let s = calculate_stats(&trades);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        if ms < best {
            best = ms;
        }
        assert_eq!(s.net_profit, first.net_profit);
    }
    println!(
        "n={n} best_ms={best:.3} checksum={:.6} winRate={:.4} profitFactor={:.6}",
        first.net_profit, first.win_rate, first.profit_factor
    );
}
