//! `ff-calendar` CLI.
//!
//! Two subcommands mirror the two legacy entry points:
//!
//! * `scrape` — `scripts/forexfactory/main.py` (CSV cache merge).
//! * `fetch` — `scripts/get_forexfactory_calendar.py` (JSON + cache).
//!
//! A bare invocation such as `ff-calendar --start ...` is treated as `scrape`
//! so the most common legacy argument lists keep working.

#![forbid(unsafe_code)]

use std::path::Path;

use clap::{Args, Parser, Subcommand, ValueEnum};
use ff_calendar::cache_cli::{self, CacheOptions};
use ff_calendar::cli_util::{parse_cli_date, parse_impact_filter};
use ff_calendar::error::{CalendarError, Result};
use ff_calendar::export_parse::ExportFormat;
use ff_calendar::incremental::{scrape_incremental, ScrapeConfig};
use ff_calendar::providers::{
    EconomicCalendarProvider, ForexFactoryExportProvider, ForexFactoryHtmlProvider,
    SavedHtmlProvider,
};
use ff_calendar::timezone;

#[derive(Parser)]
#[command(
    name = "ff-calendar",
    version,
    about = "Fetch the ForexFactory economic calendar with caching"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Fetch a range and merge it into a CSV cache (main.py).
    Scrape(ScrapeArgs),
    /// Fetch a range as JSON with a 30-minute cache (get_forexfactory_calendar.py).
    Fetch(FetchArgs),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ProviderChoice {
    #[value(name = "forexfactory-html")]
    ForexFactoryHtml,
    #[value(name = "saved-html")]
    SavedHtml,
    #[value(name = "forexfactory-export")]
    ForexFactoryExport,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ExportFormatChoice {
    Json,
    Csv,
    Xml,
    Ics,
}

impl ExportFormatChoice {
    fn to_format(self) -> ExportFormat {
        match self {
            Self::Json => ExportFormat::Json,
            Self::Csv => ExportFormat::Csv,
            Self::Xml => ExportFormat::Xml,
            Self::Ics => ExportFormat::Ics,
        }
    }
}

#[derive(Args)]
struct ScrapeArgs {
    /// Start date YYYY-MM-DD.
    #[arg(long)]
    start: Option<String>,
    /// End date YYYY-MM-DD.
    #[arg(long)]
    end: Option<String>,
    /// Output CSV file.
    #[arg(long, default_value = "forex_factory_cache.csv")]
    csv: String,
    /// IANA timezone.
    #[arg(long, default_value = "Asia/Tehran")]
    tz: String,
    /// Compatibility flag for detail-oriented updates.
    #[arg(long)]
    details: bool,
    /// Comma-separated impact levels (high,medium,low).
    #[arg(long, default_value = "")]
    impact: String,
    /// Currency codes to keep (space separated).
    #[arg(long, num_args = 1..)]
    keep_currencies: Option<Vec<String>>,
    /// Data provider.
    #[arg(long, value_enum, default_value = "forexfactory-html")]
    provider: ProviderChoice,
    /// Export format for --provider forexfactory-export.
    #[arg(long, value_enum, default_value = "json")]
    export_format: ExportFormatChoice,
    /// Saved HTML input for --provider saved-html.
    #[arg(long)]
    input: Option<String>,
    /// Enable debug logging/dumps.
    #[arg(long)]
    debug: bool,
}

#[derive(Args)]
struct FetchArgs {
    /// Start date YYYY-MM-DD.
    #[arg(long)]
    start: Option<String>,
    /// End date YYYY-MM-DD.
    #[arg(long)]
    end: Option<String>,
    /// IANA timezone.
    #[arg(long, default_value = "UTC")]
    tz: String,
    /// Bypass the cache.
    #[arg(long)]
    force_refresh: bool,
    /// Cache file path.
    #[arg(long, default_value = ".cache_calendar.json")]
    cache: String,
    /// Optional saved HTML input (offline extension).
    #[arg(long)]
    input: Option<String>,
    /// Enable debug logging/dumps.
    #[arg(long)]
    debug: bool,
}

fn resolve_dates(
    start: Option<&str>,
    end: Option<&str>,
    tzname: &str,
    needs_both: bool,
) -> Result<(chrono::NaiveDate, chrono::NaiveDate)> {
    let tz = timezone::resolve(tzname)?;
    if needs_both && (start.is_none() || end.is_none()) {
        return Err(CalendarError::msg(
            "--start and --end are required unless --provider saved-html is used",
        ));
    }
    let from = match start {
        Some(value) => parse_cli_date(value)?,
        None => timezone::now_in(tz).date_naive(),
    };
    let to = match end {
        Some(value) => parse_cli_date(value)?,
        None => from,
    };
    if to < from {
        return Err(CalendarError::msg(
            "--end must be greater than or equal to --start",
        ));
    }
    Ok((from, to))
}

fn build_provider(args: &ScrapeArgs) -> Result<Box<dyn EconomicCalendarProvider>> {
    Ok(match args.provider {
        ProviderChoice::ForexFactoryHtml => Box::new(ForexFactoryHtmlProvider::new(args.debug, 30)),
        ProviderChoice::SavedHtml => {
            let input = args.input.as_deref().ok_or_else(|| {
                CalendarError::msg("--input is required with --provider saved-html")
            })?;
            Box::new(SavedHtmlProvider::new(input, args.debug))
        }
        ProviderChoice::ForexFactoryExport => Box::new(ForexFactoryExportProvider::new(
            args.export_format.to_format(),
            args.debug,
            30,
        )),
    })
}

fn run_scrape(args: &ScrapeArgs) -> Result<()> {
    let needs_both = !matches!(args.provider, ProviderChoice::SavedHtml);
    let (from, to) = resolve_dates(
        args.start.as_deref(),
        args.end.as_deref(),
        &args.tz,
        needs_both,
    )?;
    let provider = build_provider(args)?;
    let impact_filter = parse_impact_filter(&args.impact);
    let all_dates = matches!(args.provider, ProviderChoice::SavedHtml)
        && !(args.start.is_some() && args.end.is_some());
    let config = ScrapeConfig {
        output_csv: Path::new(&args.csv),
        tzname: &args.tz,
        scrape_details: args.details,
        impact_filter: impact_filter.as_deref(),
        keep_currencies: args.keep_currencies.as_deref(),
        all_dates,
    };
    let outcome = scrape_incremental(&*provider, from, to, &config)?;
    eprintln!(
        "Done. Added/updated {} provider rows ({} fetched).",
        outcome.added, outcome.provider_rows
    );
    Ok(())
}

fn main() {
    let mut argv: Vec<String> = std::env::args().collect();
    if let Some(first) = argv.get(1) {
        if !matches!(
            first.as_str(),
            "scrape" | "fetch" | "help" | "-h" | "--help" | "-V" | "--version"
        ) {
            argv.insert(1, "scrape".to_string());
        }
    }
    let cli = Cli::parse_from(argv);
    let code = match cli.command {
        Commands::Scrape(args) => match run_scrape(&args) {
            Ok(()) => 0,
            Err(error @ CalendarError::InvalidTimezone(_)) => {
                eprintln!("error: {error}");
                2
            }
            Err(error @ CalendarError::InvalidDateTime(_)) => {
                eprintln!("error: {error}");
                2
            }
            Err(CalendarError::Message(message)) => {
                eprintln!("error: {message}");
                2
            }
            Err(error) => {
                eprintln!("error: {error}");
                4
            }
        },
        Commands::Fetch(args) => {
            let options = CacheOptions {
                start: args.start,
                end: args.end,
                tzname: args.tz,
                force_refresh: args.force_refresh,
                cache_path: args.cache.into(),
                input: args.input.map(Into::into),
                debug: args.debug,
            };
            match cache_cli::run(&options) {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("error: {error}");
                    2
                }
            }
        }
    };
    std::process::exit(code);
}
