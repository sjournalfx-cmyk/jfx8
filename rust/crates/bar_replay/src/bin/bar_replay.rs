//! `bar_replay` CLI.
//!
//! The original script was a hard-coded interactive loop over MT5. This port
//! keeps the same commands (`n`, `b`, `s`, `c`, `stats`, `q`) and adds a
//! deterministic `--batch` mode for parity testing.

#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::path::PathBuf;

use bar_replay::engine::{ReplayEngine, Side};
use bar_replay::summary::{format_time, position_label, render_json, render_text};
use clap::{Parser, ValueEnum};
use serde_json::Value;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SummaryFormat {
    Text,
    Json,
}

#[derive(Parser)]
#[command(
    name = "bar_replay",
    version,
    about = "Deterministic bar replay over a CSV feed"
)]
struct Args {
    /// CSV bar feed (time,open,high,low,close,...).
    #[arg(long)]
    bars: Option<PathBuf>,
    /// Instrument label.
    #[arg(long, default_value = "EURUSD")]
    symbol: String,
    /// Starting balance.
    #[arg(long, default_value_t = 10_000.0)]
    initial_balance: f64,
    /// Lots used by batch `b`/`s` commands.
    #[arg(long, default_value_t = 0.1)]
    lots: f64,
    /// Comma-separated batch commands (for example "n,n,b,n,c,q").
    #[arg(long)]
    batch: Option<String>,
    /// Summary format for batch mode.
    #[arg(long, value_enum, default_value = "text")]
    summary: SummaryFormat,
}

fn print_summary(engine: &ReplayEngine, format: SummaryFormat) {
    match format {
        SummaryFormat::Text => print!("{}", render_text(engine)),
        SummaryFormat::Json => {
            let value = render_json(engine);
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| Value::Null.to_string())
            );
        }
    }
}

fn show_stats(engine: &ReplayEngine) {
    let stats = engine.stats();
    println!("\n{}", "=".repeat(30));
    println!("REPLAY PERFORMANCE");
    println!("{}", "=".repeat(30));
    println!("Initial Balance: ${}", stats.initial_balance);
    println!("Final Balance:   ${:.2}", stats.final_balance);
    println!("Total PnL:       ${:.2}", stats.total_pnl);
    println!("Trades Taken:    {}", stats.trades);
    if let Some(rate) = stats.win_rate {
        println!("Win Rate:        {rate:.1}%");
    }
    println!("{}", "=".repeat(30));
}

fn load_engine(args: &Args) -> Result<ReplayEngine, String> {
    let Some(path) = &args.bars else {
        return Err(
            "the Rust port reads CSV bar feeds; pass --bars <file> (MetaTrader5 is out of scope for Phase 1)"
                .to_string(),
        );
    };
    let bars = bar_replay::load_bars_csv(path).map_err(|error| error.to_string())?;
    Ok(ReplayEngine::new(
        args.symbol.clone(),
        args.initial_balance,
        bars,
    ))
}

fn interactive(engine: &mut ReplayEngine) {
    if engine.is_empty() {
        eprintln!("Error: no bars loaded.");
        return;
    }
    if let Some(bar) = engine.current_bar() {
        println!("Fetching {} bars for {}...", engine.len(), engine.symbol);
        println!(
            "Data Loaded. Replay starting from {}",
            format_time(bar.time)
        );
    }
    println!(
        "\nCOMMANDS: (n) Next Bar | (b) Buy | (s) Sell | (c) Close | (stats) Show Stats | (q) Quit"
    );
    while let Some(bar) = engine.current_bar().copied() {
        print!(
            "\r[{}] Price: {:.5} | Pos: {} | Equity: ${:.2} >> ",
            format_time(bar.time),
            bar.close,
            position_label(engine),
            engine.equity
        );
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        match line.trim().to_lowercase().as_str() {
            "n" | "" => {
                if !engine.next_bar() {
                    break;
                }
            }
            "b" => {
                if let Err(error) = engine.open_trade(Side::Buy, 0.1) {
                    println!("warning: {error}");
                }
            }
            "s" => {
                if let Err(error) = engine.open_trade(Side::Sell, 0.1) {
                    println!("warning: {error}");
                }
            }
            "c" => {
                if let Err(error) = engine.close_trade() {
                    println!("warning: {error}");
                }
            }
            "stats" => show_stats(engine),
            "q" => break,
            _ => println!("Unknown command."),
        }
    }
    show_stats(engine);
}

fn main() {
    let args = Args::parse();
    let mut engine = match load_engine(&args) {
        Ok(engine) => engine,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    };
    if let Some(batch) = &args.batch {
        for warning in engine.execute_batch(batch, args.lots) {
            eprintln!("warning: {warning}");
        }
        print_summary(&engine, args.summary);
        return;
    }
    interactive(&mut engine);
}
