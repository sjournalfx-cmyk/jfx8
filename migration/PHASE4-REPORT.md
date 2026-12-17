# Phase 4 Report — WebAssembly Analytics Core (`jfx_stats`)

New crate `rust/crates/jfx_stats` (pure Rust lib, no I/O, no env config)
plus `wasm-bindgen` JSON exports built with
`wasm-pack build --target web` into `rust/crates/jfx_stats/pkg/`
(gitignored, 280 KB wasm) and a typed TS wrapper at `rust/wasm/jfxStats.ts`.
**No existing React/TS file was edited** — wiring the wrapper into
`Analytics.tsx`/`Dashboard.tsx` is a later decision. `git status` shows
only `rust/**` and `migration/**` touched (plus `Cargo.lock`).

Verification: earlier phases intact — `cargo test --workspace` =
**219 passed, 0 failed** (195 pre-existing + 24 new).
`cargo clippy --all-targets --workspace -- -D warnings` clean,
`cargo fmt --check` clean, every Rust file ≤400 LOC (max 395,
telemetry census: 10 src files, 1,972 code LOC, 11.8% docs/comments,
5 max nesting, 0 unsafe blocks), `#![forbid(unsafe_code)]` in the lib
and the bench example. The TS wrapper syntax-checks via esbuild.

Outputs: `migration/phase4-blueprint.md`,
`migration/phase4_infographic.html`, this report,
`rust/parity_stats.sh` (+ `parity_stats_harness.mjs`,
`parity_stats_entry.ts`), telemetry appended to
`migration/migration_telemetry.json` (opportunities 32→40, test
iterations +5, parity iterations +2, benchmarks now 12 — the 8
prior-phase entries were restored after the stage-keyed logger
replaced them, prior census/spotlight preserved under
`census_phase3`/`spotlight_phase3`, `story_phase4` added without
touching earlier story keys).

## What was ported

The pure maths only; no React component was ported.

- `lib/statsUtils.ts::calculateStats` → `calculate_stats`: win rate,
  profit factor, gross/net, expectancy, avg win/loss, RR ratio,
  commissions/fees/swap totals, hold-time averages (overall/win/loss/BE),
  daily PnL + day counts/streaks, trade streaks, %-free drawdown
  (max/avg, peak init 0), per-pair stats + best/worst pair,
  `avgPlannedR`, `avgRealizedR` (PnL-at-stop-loss risk),
  `validRealizedRCount`. Single-pass accumulation in input order +
  one stable chronological sort — the TS rescans the array ~15 times.
- `lib/trade-calculations.ts` → `calculate_pnl`, `calculate_pnl_at_price`,
  `get_pip_size`, `calculate_risk_reward` (JS `parseFloat` prefix
  semantics, `toFixed(2)` rounding), `get_session_from_time`.
- `lib/analyticsUtils.ts` → completed-filter, chronological sort,
  `trade_timestamp_ms` (invalid dates → 0, as TS).
- Dashboard inline memos → `dashboard_summary` (Pending in the
  denominator, profit factor as the capped string `"9.9"`),
  `current_streak`, `equity_curve` (starts `[0]`, all trades).
- `DrawdownOverTimeWidget` inline → `drawdown_series_pct`
  (starting-balance %-drawdown series).
- `MomentumStreakWidget` inline → `momentum_streaks`
  (`setupId`-grouped runs).
- `SessionWidgets` inline + `lib/timeUtils.ts` SAST hour →
  `session_breakdown` (fixed Asian/London/Overlap/New York buckets),
  `hourly_breakdown`, `hourly_ranking`. SAST is the default
  `Africa/Johannesburg` = fixed UTC+02:00: time-only and naive
  datetimes keep their literal hour, `Z`/offset instants convert,
  date-only strings are UTC midnight → hour 2 (JS `Date` semantics).

Excluded deliberately (documented in the blueprint):
`Analytics.tsx` equity merging cash transactions/bridge balance,
weekday×hour matrix, currency-strength/revenue-matrix widgets,
all rendering.

Finite/infinite handling: serde_json would emit `null` for `Infinity`
profit factors, so non-finite floats serialize as `"__INF__"` /
`"__NEG_INF__"` / `"__NAN__"` sentinels and the TS wrapper revives
them — `TradeStats.profitFactor` really is `Infinity` in TS-land,
exactly like the original.

## Preserved legacy bugs (parity over fixes, all logged)

1. `avgWin` includes positive-PnL BE trades in gross profit
   (`statsUtils.ts:32`); expectancy reuses the all-completed win rate.
2. `validRealizedRCount` checks `stopLoss > 0`, a different predicate
   from the one feeding `avgRealizedR`.
3. Drawdown peak/equity start at 0 — no starting-balance awareness.
4. Daily buckets silently drop non-`YYYY-MM-DD` dates while `netProfit`
   includes those trades, so `avgDailyPnL` can exceed the daily sum.
5. Dashboard PF `"9.9"` string vs `statsUtils` `Infinity` — both ported.
6. Session regex order checks London before Overlap, so
   `"London/NY Overlap"` lands in the London bucket, not Overlap.
7. Hourly widget would throw on time-only hours 24–99
   (`stats[hour]` undefined) — the Rust port guards instead; this is
   the one deliberate divergence, unreachable in parity fixtures
   (valid hours only) and recorded here and in telemetry.

## Verification

- Crucible converged in **5 logged iterations** (cap 5):
  (1) compile errors (stray attr, missing `Clone`);
  (2) test-helper type errors;
  (3) 19/21 tests — my bug: missing `rename = "entryPrice"` silently
      zeroed entry prices, plus one wrong test expectation vs TS
      regex order;
  (4) clippy lints on a green test run;
  (5) ≤400 LOC split (new `trade_time.rs`, `stats_ser.rs`,
      `stats_agg.rs`, `tests/stats_unit.rs`) + extraction repairs.
  Final: 24/24 new tests (21 unit + 2 proptest invariants + 1 doc-test
  + the 3 `statsUtils.test.ts` cases ported verbatim), clippy/fmt clean.
- Parity (`rust/parity_stats.sh`): esbuild-bundles the **original**
  `lib/statsUtils.ts` / `lib/trade-calculations.ts` /
  `lib/analyticsUtils.ts` / `lib/timeUtils.ts` and diffs them in Node
  against the WASM build. Component-inline maths (Dashboard, streaks,
  drawdown widget, session/hourly memos) is compared against verbatim
  extracted reference snippets in the harness, labelled as such.
  **2337/2337 checks passed** (handcrafted edge fixtures + 5 seeded
  200-trade sets + per-trade PnL probes), tolerance 1e-9 abs+rel,
  **max abs error 9.1e-13**. Iteration 1 caught the date-only
  SAST-hour divergence (UTC midnight → 2, not 0); iteration 2 clean.
- Benchmark (10k synthetic trades, best-of-5): legacy TS in Node
  **49.3 ms**; WASM incl. JSON codec **49.0 ms** (codec dominates —
  the compute is not the bottleneck at this size); native release
  **8.1 ms** (~6.1× TS), peak RSS 8.9 MB. Checksum identical across
  native runs. Real PGO was attempted (instrumented build ran clean)
  and **blocked** by the same tooling mismatch as Phases 2b/3:
  rustc LLVM 23.1.5 writes profraw v11, available `llvm-profdata`
  (≤22) expects v10. Fallback `-Ctarget-cpu=native` measured 8.9 ms
  (within noise of baseline); fat LTO is already on.

## Known divergences / limits (honest list)

- Hourly guard for hours 24–99 (above) — TS throws, Rust skips.
- SAST conversion assumes the default `Africa/Johannesburg` timezone.
  If app code ever calls `setDefaultTimezone()` with another zone,
  session/hourly results diverge (documented in the blueprint).
- Chronological ordering uses UTC-civil timestamps instead of host
  local time; ordering of valid timestamps is identical, but mixed
  naive/`Z` hold-time pairs can differ from a browser in a non-UTC
  host timezone by the host offset.
- `calculate_risk_reward` `toFixed(2)` uses Rust formatting; exact
  `.xx5` binary-tie cases could round differently from JS (fixtures
  avoid ties; flagged, not observed).
- String-typed `commissions`/`fees`/`swap` would string-concatenate
  in TS (`(t.fees || 0)`); the port coerces numerically. The typed
  `Trade` interface declares these as numbers.
- `TimeAnalysisMatrixWidget` (weekday×hour) and the cash-transaction
  equity merge are not ported — listed as follow-ups.
- Coverage % was not instrumented (no tarpaulin here); census records
  0.0 rather than an invented number. The parity harness (2337
  checks) is the branch evidence.
- WASM pkg is built and verified locally but gitignored per spec;
  CI must run `wasm-pack build --target web rust/crates/jfx_stats`
  (or the wrapper import fails). The app does not import it yet.
