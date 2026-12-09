# Phase 1 Blueprint — ForexFactory Calendar + Bar Replay → Safe Rust

Project: **JournalFX Phase 1 (ForexFactory + Bar Replay)**
Legacy language: **Python 3**
Target: **Cargo workspace `rust/` (safe Rust, no `unsafe`)**
Scope: `scripts/forexfactory/**`, `scripts/get_forexfactory_calendar.py`, `bar_replay.py`.
Explicitly out of scope: every MetaTrader5 helper (`scripts/mt5.py`,
`open_position.py`, `close_position.py`, `close_all.py`, `get_history.py`,
`public/jfx_bridge*.py`, `public/build_bridge.py`), `vps-manager-main.py`, all
TypeScript/React, `api/`, and `.github/`. The Python originals are not deleted or
edited.

---

## 1. Codebase Audit, Legacy Census & Latent Bugs Discovered

Automated baseline census (`telemetry.py scan-codebase --phase before`, staged
copy of only the in-scope files):

| Metric | Value |
| --- | --- |
| Legacy files scanned | 16 |
| Code LOC | 1,283 |
| Comment LOC / density | 25 / 1.9% |
| Max file LOC | 177 |
| Average file LOC | 82 |
| Files ≤ 400 LOC | 100% |
| Max nesting depth | 7 |
| Average function length | 17 LOC |
| Raw memory/state hazards | 10 |

The legacy surface is small but pandas-heavy (`csv_util.py`,
`cache_validation.py`, `incremental.py`) and one file (`bar_replay.py`) is
hard-wired to `MetaTrader5`. The biggest risks are not raw memory safety (it is
Python) but **silent data loss**, **state leakage in the HTML parser**, and an
**untestable replay core**.

### Latent bugs / undefined behaviours found

1. **Short-feed crash** — `bar_replay.py:23` initializes `current_idx = 20`
   before data length is known; `self.data.iloc[20]` raises `IndexError` for any
   feed shorter than 21 bars.
2. **Stale equity after open** — `bar_replay.py:78-90` records a position but
   never recomputes floating equity, so the status line lies until the next bar.
3. **Duplicate-index `Detail` lookup** — `scripts/forexfactory/csv_util.py:140`
   indexes a non-unique `unique_key`; `.at[key, "Detail"]` can return a `Series`,
   making the subsequent truthiness test ambiguous or raising.
4. **Misleading validation report** — `scripts/forexfactory/cache_validation.py:161`
   computes `legacy_rows_in_range` with the same missing-source expression as
   `missing_source_rows` (never actually inspects `schema_source`).
5. **Corrupt cache becomes data loss** — `scripts/forexfactory/csv_util.py:38-40`
   swallows every CSV parse error and returns an empty frame, which a later
   atomic write can persist, erasing recoverable history.
6. **HTML cell-state leak** — `scripts/forexfactory/providers/forexfactory_html.py:47`
   clears `current_cell` on `</td>` and `</tr>` but never at `<tr>` start; a
   malformed row that never closes its cell leaves stale column state that the
   next row can inherit.
7. **Unbounded HTTP read** — `scripts/forexfactory/providers/http.py:37-52`
   reads the entire response into memory with only a socket timeout and no size
   cap.
8. **Replay is not headless-testable** — `bar_replay.py:1` imports
   `MetaTrader5` at module import time, coupling pure PnL logic to the broker
   terminal.
9. **Silent cache I/O failures** — `scripts/get_forexfactory_calendar.py:46,61`
   use bare `except` blocks around cache read/write, hiding disk/permission
   errors.
10. **Traceback on bad date** — `scripts/get_forexfactory_calendar.py:49` calls
    `strptime` outside error handling, so `--start 2024-13-99` aborts with a
    stack trace instead of a usage error.
11. **Dead validation helpers** — `scripts/forexfactory/cache_validation.py:88-118`
    defines `_parse_iso_date`, `_canonical_datetime_series`,
    `_canonical_date_series`, `_missing_key_mask` but never uses them.
12. **pandas `iloc` in the replay loop** — `bar_replay.py:65,83,88,97,105,133`
    allocates a `Series` wrapper for each field access.

---

## 2. Target Safe Rust Architecture & Module Graph

```
rust/
├── Cargo.toml                     # workspace, forbid(unsafe_code) in every crate root
├── parity.sh                      # Python vs Rust differential harness
├── fixtures/                      # new synthetic fixtures + offline Python harness
│   ├── ff_calendar_sample.html
│   ├── bars.csv
│   └── py_bar_replay_harness.py
├── crates/
│   ├── ff_calendar/
│   │   ├── src/lib.rs             # #![forbid(unsafe_code)], re-exports, crate docs
│   │   ├── src/error.rs           # ProviderError / CalendarError
│   │   ├── src/timezone.rs        # IANA tz parse + helpers (chrono-tz)
│   │   ├── src/date_logic.rs      # ?range= / ?month= builders
│   │   ├── src/normalizer.rs      # CalendarRow, normalize_event(s), datetime parsing
│   │   ├── src/page_detection.rs  # security/consent/empty-body classification
│   │   ├── src/http.rs            # fetch_url, title/body/link extraction, debug dump
│   │   ├── src/html_parser.rs     # calendar row parser + week iteration
│   │   ├── src/providers/…        # base, saved_html, forexfactory_html, forexfactory_export
│   │   ├── src/csv_util.rs        # CSV schema, normalize/merge, atomic write
│   │   ├── src/incremental.rs     # scrape_incremental pipeline
│   │   ├── src/cache_validation.rs# ValidationReport + formatter
│   │   ├── src/cache_cli.rs       # get_forexfactory_calendar JSON cache behaviour
│   │   ├── src/bin/ff-calendar.rs # CLI: `scrape` (main.py) & `fetch` (calendar JSON)
│   │   └── tests/…                # fixture + property tests
│   └── bar_replay/
│       ├── src/lib.rs             # #![forbid(unsafe_code)], Bar, Trade, ReplayEngine
│       ├── src/bars.rs            # CSV bar feed loader (no MT5 dependency)
│       ├── src/engine.rs          # deterministic replay, PnL, stats
│       ├── src/summary.rs         # text/JSON summary rendering
│       ├── src/bin/bar_replay.rs  # interactive + batch CLI
│       └── tests/…                # fixture + property tests
```

### Mapping table

| Legacy file & symbol | Target Rust module & type/fn | Transformation |
| --- | --- | --- |
| `scripts/forexfactory/normalizer.py::normalize_event` | `normalizer.rs::normalize_event` → `CalendarRow` | Dict → typed struct; keeps all 21 legacy+canonical fields. |
| `normalizer.py::parse_event_datetime` | `normalizer.rs::parse_event_datetime` | dateutil → explicit chrono formats + IANA tz. |
| `date_logic.py::build_url_for_*` | `date_logic.rs` | 1:1, returns `String`. |
| `page_detection.py` | `page_detection.rs` | Regex normalizer; same signal lists. |
| `providers/http.py` | `http.rs` | `urllib` → `ureq`, size cap 8 MiB, 25 s timeout. |
| `providers/forexfactory_html.py` | `html_parser.rs` + `providers/html.rs` | Custom HTMLParser → safe tag tokenizer; clears cell state per row. |
| `providers/saved_html.py` | `providers/saved_html.rs` | 1:1 offline provider. |
| `providers/forexfactory_export.py` | `providers/export.rs` | JSON/CSV/XML/ICS parsers via serde/csv/regex. |
| `csv_util.py` | `csv_util.rs` | pandas DataFrame → `Vec<CalendarRow>` with stable sort + explicit dedupe. |
| `incremental.py` | `incremental.rs` | 1:1 pipeline, filter helpers. |
| `cache_validation.py` | `cache_validation.rs` | Report struct; fixes `legacy_rows_in_range`. |
| `main.py` CLI | `ff-calendar scrape` | All flags preserved. |
| `get_forexfactory_calendar.py` | `ff-calendar fetch` / `cache_cli.rs` | 30 min TTL cache, stale fallback; ISO JSON output. |
| `bar_replay.py::BarReplayEngine` | `bar_replay::ReplayEngine` | pandas/MT5 removed; `Vec<Bar>` SoA-friendly feed. |
| `bar_replay.py` CLI | `bar_replay` binary | Interactive commands preserved; adds batch/JSON. |

Every source file targets **≤ 400 LOC** (hard ceiling 600). Every crate root
declares `#![forbid(unsafe_code)]`.

---

## 3. API Ergonomics & Call-Site Modernization

**Before (Python, implicit dict schema):**

```python
events = provider.fetch_events(start_dt, end_dt, tzname=args.tz)
result = {"data": events, "source": "ForexFactory", "timestamp": time.time()}
```

**After (typed, offline-testable provider):**

```rust
let provider = SavedHtmlProvider::new(fixture);
let rows: Vec<CalendarRow> = provider
    .fetch_events(start, end, "UTC", &FetchOptions::default())?;
let payload = serde_json::json!({ "data": rows.iter().map(CalendarRow::to_json).collect::<Vec<_>>() });
```

**Before (Python replay coupled to MT5):**

```python
rates = mt5.copy_rates_from_pos(self.symbol, self.timeframe, 0, self.bars_to_fetch)
```

**After (feed abstraction, no broker in the core):**

```rust
let bars = BarFeed::from_csv(path)?;
let mut engine = ReplayEngine::new(10_000.0, bars);
engine.execute_batch(&["n", "b", "n", "c"])?;
```

---

## 4. Test Harness, Property Fuzzing & Parity Strategy

- **Unit + doc tests** for every parser, date builder, normalizer branch, CSV
  merge/dedupe, page classifier, validation report and replay state machine.
- **Property tests (`proptest`)**: tz round-trips, CSV header idempotence,
  normalization idempotence, PnL sign/monotonicity, dedupe stability.
- **No network in tests**: saved HTML fixture `fixtures/ff_calendar_sample.html`
  and `fixtures/bars.csv`. HTTP paths are only exercised through pure helpers
  (`extract_title`, `body_text`, `discover_export_links`,
  `calendar_rows_present`, `classify`).
- **Differential parity (`rust/parity.sh`)**:
  1. Python `forexfactory.main --provider saved-html` vs Rust
     `ff-calendar scrape` on the same HTML fixture → CSV `diff`.
  2. Python `parse_calendar_html` JSON vs Rust `ff-calendar fetch --input` →
     normalized JSON `diff`.
  3. Python stub-MT5 harness vs Rust `bar_replay --batch --summary text` on the
     same `bars.csv` and command script → text `diff`.
- **Epsilon**: monetary PnL is rounded to 2 decimals, prices to 5, so the
  documented tolerance is `0.00` at the rendered precision (`1e-5` at input
  price scale).

---

## 5. 4-Stage Benchmarking & PGO Pipeline Plan

| Stage | Plan |
| --- | --- |
| `legacy_baseline` | Measured: 730 ms combined, 87.18 MB peak RSS. |
| `safe_rust` | Idiomatic `Vec<CalendarRow>` / `Vec<Bar>`, zero pandas. Measure same fixture workload. |
| `soa_simd` | Bars already Struct-of-Arrays-friendly (flat vector, no boxing); reuse hot buffers in CSV merge. |
| `pgo_lto` | Try `-Cprofile-generate`/`llvm-profdata`; if `llvm-profdata` is absent use the documented `-C target-cpu=native -C lto=fat -C codegen-units=1` fallback and record it honestly. |

`Cargo.toml` release profile: `opt-level = 3`, `lto = "fat"`,
`codegen-units = 1`.

---

## 6. Phased Execution Roadmap

1. **Scaffold** workspace + `#![forbid(unsafe_code)]` crate roots and fixtures.
2. **ff_calendar core**: timezone, normalizer, date logic, page detection.
3. **Providers**: saved-html first (offline), then HTML fetch, then export.
4. **Persistence**: CSV normalize/merge/atomic write, incremental pipeline.
5. **CLIs**: `ff-calendar scrape`, `ff-calendar fetch` (cache), validation report.
6. **bar_replay**: feed loader, engine, batch/interactive CLI.
7. **Verification**: unit/doc/property tests, clippy, self-heal ≤ 5 iterations.
8. **Parity**: run `rust/parity.sh` against Python; fix divergences ≤ 5 rounds.
9. **Bench/PGO**, after-census, spotlight, story, infographic, final report.

### Open questions / deliberate deferrals

- Live network providers (`forexfactory-html`, `forexfactory-export`) are ported
  but never exercised by tests or parity (no network by requirement); only their
  pure parsing/classification helpers are covered.
- dateutil's full fuzzy grammar cannot be reproduced exactly; the Rust parser
  covers ISO-8601, `YYYY-MM-DD [H:MMam/pm]`, and common FF/ICS formats. Any
  exotic input is documented as a residual gap.
- The cache file location is configurable (`--cache`, default
  `.cache_calendar.json` in CWD) instead of living next to the Python script.
