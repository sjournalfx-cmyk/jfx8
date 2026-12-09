# Phase 1 Migration Report — JournalFX Python → Safe Rust

**Status:** complete, validated offline. No Python originals, MT5 scripts,
production API routes, or TypeScript/React files were modified. Nothing was
committed or pushed as part of this phase.

## 1. Scope

Migrated:

- `scripts/forexfactory/**` — normalization, CSV cache merge, validation,
  export parsing, HTML provider, incremental runner.
- `scripts/get_forexfactory_calendar.py` — JSON fetch/cache entry point.
- `bar_replay.py` — replay engine and command loop.

Deliberately out of scope: `scripts/mt5.py`, `open_position.py`,
`close_position.py`, `close_all.py`, `get_history.py`, `public/jfx_bridge*.py`,
`public/build_bridge.py`, `vps-manager-main.py`, `api/**`, `jfx-mobile/**`, and
anything under `.github/`.

## 2. Deliverables

| Path | Purpose |
|---|---|
| `rust/Cargo.toml` | Workspace, pinned dependencies, release profile (`opt-level=3`, fat LTO, `codegen-units=1`). |
| `rust/crates/ff_calendar/` | Calendar library + `ff-calendar` binary. |
| `rust/crates/bar_replay/` | Replay library + `bar_replay` binary. |
| `rust/fixtures/` | Saved HTML, bar CSV, Python parity harnesses. |
| `rust/parity.sh` | Offline A/B gate for CSV, JSON, and replay text output. |
| `migration/phase1-blueprint.md` | Audit and 6-section migration blueprint. |
| `migration/migration_telemetry.json` | Measured census, tests, parity, benchmarks, story. |
| `migration/phase1_infographic.html` | Interactive scorecard/infographic. |
| `migration/PHASE1-REPORT.md` | This report. |

Every Rust source file starts with `#![forbid(unsafe_code)]` where applicable;
the libraries and binaries contain zero `unsafe` blocks.

## 3. Architecture

### `ff_calendar`

- `normalizer` — typed `CalendarRow` carrying both legacy (`DateTime`,
  `Currency`, …) and canonical (`date`, `datetime_local`, …) columns.
- `html_token` / `html_parser` — small tolerant tokenizer and table parser;
  no browser or HTML5 dependency.
- `providers/{saved_html,html,forexfactory_export}` — offline fixture, live HTML,
  and JSON/CSV/XML/ICS export providers behind one trait.
- `incremental`, `csv_util`, `cache_validation` — merge, atomic write, dedupe,
  and validator-compatible reporting.
- `cache_cli` — 30-minute JSON cache with stale-cache fallback.
- `bin/ff-calendar` — `scrape` (legacy `main.py`) and `fetch` (legacy
  `get_forexfactory_calendar.py`), plus a bare-argument compatibility shim.

### `bar_replay`

- `bars` — header CSV loader into a flat `Vec<Bar>`.
- `engine` — typed `Side`, `Position`, `Trade`, deterministic replay, floating
  equity, 100,000-unit contract PnL, batch command execution.
- `summary` — parity text and structured JSON summaries.
- `bin/bar_replay` — interactive commands and `--batch` for reproducible tests.

## 4. Latent legacy defects addressed

1. **Short feed crash** — legacy `current_idx = 20` indexed before the feed
   length was known. The port clamps the start index to the last available bar.
2. **Stale equity after opening** — `open_trade` now recomputes equity from the
   current close.
3. **Duplicate-index `Detail` lookup** — pandas `.at` on a non-unique index is
   replaced by a key→position map, so only an empty `Detail` is filled.
4. **Misleading cache report** — `legacy_rows_in_range` now counts rows whose
   `schema_source` is `legacy`.
5. **Corrupt cache data loss** — parse errors propagate instead of becoming an
   empty frame; writes are atomic.
6. **HTML cell-state leak** — cell state is reset at `<tr>` start as well as on
   `</td>`/`</tr>`.
7. **Unbounded HTTP read** — responses are capped at 8 MiB and explicitly
   rejected when larger.
8. **Headless replay** — no `MetaTrader5` import; the engine consumes CSV and is
   deterministic.
9. **pandas hot-loop indexing** — replaced by direct `Vec<Bar>` access.
10. **Swallowed cache exceptions / raw date tracebacks** — cache failures are
    surfaced or handled explicitly, and invalid CLI dates return usage errors.
11. **Dead validation helpers** — not ported.

## 5. Verification

### Tests and static checks

```sh
cd rust
cargo test --workspace --all-targets
cargo test --workspace --doc
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo llvm-cov --workspace --all-targets --summary-only
```

Results:

- **94 tests passed, 0 failed** (unit + property-based + CLI integration + doc).
- **Line coverage: 80.8%**, region coverage 81.0%.
- **Clippy: 0 warnings** with `-D warnings`.
- **rustfmt: clean.**
- After census: 33 files, 4,357 code LOC, 585 comment LOC (13.4%), max file 369
  LOC, depth 6, avg function 17 LOC, 0 unsafe blocks, `forbid(unsafe_code)` on.

### Differential parity

`rust/parity.sh` runs three offline comparisons:

1. Python `forexfactory.main` saved-HTML → CSV vs Rust `ff-calendar scrape`.
2. Python `parse_calendar_html` JSON vs Rust `ff-calendar fetch --input`.
3. Python `bar_replay.py` via stubbed-MT5 harness vs Rust `bar_replay --batch`.

Both iterations are recorded in telemetry; the final run is **3/3 parity
checks, zero divergence**:

```text
[parity] ForexFactory saved-HTML -> CSV
[parity] ForexFactory saved-HTML -> JSON rows
JSON rows match (6 events)
[parity] bar replay batch -> text summary
[parity] PASS
```

The first iteration exposed only harness noise (legacy engine chatter on
stdout); redirecting stdout inside the harness fixed it. No algorithmic
divergence was found.

## 6. Performance

Combined fixture workload: FF saved-HTML scrape plus replay batch.

| Stage | Wall time | Peak RSS | Speedup vs legacy |
|---|---:|---:|---:|
| Legacy Python baseline | 730 ms | 87.18 MB | 1.00x |
| Initial safe Rust (release, no PGO) | 3.67 ms | 7.20 MB | 198.9x |
| SoA/SIMD stage | 3.67 ms | 7.20 MB | 198.9x (not applicable) |
| PGO + fat LTO | 3.66 ms | 6.60 MB | 199.5x |

The SoA/SIMD stage is intentionally unchanged: both remaining hot paths are
scalar string/f64 kernels, and the replay feed is already a flat `Vec<Bar>`.
Adding SIMD would not exercise a real data-parallel loop.

PGO was performed for real: instrumented release build, 40 FF runs + 400 replay
runs, `llvm-profdata merge`, then rebuild with `-Cprofile-use`. The measured
difference is inside noise on this tiny fixture, and is reported as such rather
than as a fabricated gain. The dominant win is removing Python/pandas startup
and per-access allocation.

## 7. Deviations and limitations

- **No live network tests.** All tests and parity runs use fixtures. Live
  ForexFactory fetching exists but was not exercised against the site.
- **MT5 is not ported.** Phase 1 replay consumes CSV; the MT5 bridge remains
  Python and untouched.
- **`fetch --input` is a new offline extension** of the JSON path, used solely
  to make parity deterministic. It does not change the live JSON behavior.
- **Replay `--batch` is a new deterministic surface**; interactive commands keep
  the original `n/b/s/c/stats/q` semantics.
- **Coverage excludes live HTML provider paths** because they require network.
  Offline saved-HTML, cache, merge, validation, export parsing, and both CLIs are
  covered.

## 8. Reproduce

```sh
cd rust
cargo test --workspace --all-targets
cargo test --workspace --doc
cargo clippy --all-targets -- -D warnings
./parity.sh

# Manual parity runs
PYTHONPATH=../scripts /tmp/jfxvenv/bin/python -m forexfactory.main \
  --provider saved-html --input fixtures/ff_calendar_sample.html \
  --start 2024-12-23 --end 2024-12-24 --tz UTC --csv /tmp/py_ff.csv
target/debug/ff-calendar scrape --provider saved-html \
  --input fixtures/ff_calendar_sample.html \
  --start 2024-12-23 --end 2024-12-24 --tz UTC --csv /tmp/rs_ff.csv
diff -u /tmp/py_ff.csv /tmp/rs_ff.csv

/tmp/jfxvenv/bin/python fixtures/py_bar_replay_harness.py --format text
target/debug/bar_replay --bars fixtures/bars.csv \
  --batch "n,n,b,n,n,n,c,n,s,n,n,c,q" --summary text
```

## 9. Telemetry artifacts

- `migration/migration_telemetry.json` — before/after census, 12 opportunities,
  4 test iterations, 2 parity iterations, 4 benchmark stages, spotlight, story.
- `migration/phase1_infographic.html` — rendered scorecard (speed, memory,
  safety, parity, quality, hygiene, simplicity, cost).
- `migration/phase1-blueprint.md` — design rationale and parity plan.
