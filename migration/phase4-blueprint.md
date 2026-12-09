# Phase 4 Blueprint — WebAssembly Analytics Core (`lib/statsUtils.ts` → `rust/crates/jfx_stats`)

Stage 0 confirmation granted by the task (local, trusted checkout). No original
TS/Python file, `vercel.json`, `package.json`, or `.github/` was modified; the
new TS wrapper `rust/wasm/jfxStats.ts` is not imported by any app code yet.

## 1. Codebase audit, legacy census & latent bugs

In-scope pure maths (React components themselves are **not** ported):

| Legacy source | Pure functions found |
|---|---|
| `lib/statsUtils.ts:15` `calculateStats` | win rate, profit factor, gross/net, expectancy, avg win/loss, RR, streaks, hold times, daily PnL + daily streaks, drawdown (peak init 0), pair stats/best/worst, `avgPlannedR` (`trade.rr`), `avgRealizedR` (via PnL-at-stop-loss), `validRealizedRCount`, totals incl. commissions/fees/swap, `openTrades` (Pending in the *input*) |
| `lib/analyticsUtils.ts:3` | `isCompletedTrade`, `getCompletedTrades`, `getTradeTimestamp`, `sortTradesChronologically` |
| `lib/trade-calculations.ts:46,123,127,131,170` | `getPipSize`, `calculatePnL`, `calculatePnLAtPrice`, `calculateRiskReward`, `getSessionFromTime` |
| `components/Dashboard.tsx:646,662,683` | inline: equity curve (all trades, starts `[0]`), current streak (walk back), quick summary (all-trades denominator, PF capped to string `"9.9"`) |
| `components/analytics/DrawdownOverTimeWidget.tsx:21` | inline: %-drawdown series from a starting balance |
| `components/analytics/MomentumStreakWidget.tsx:13` | inline: streaks over `setupId`-grouped runs (no Pending filter) |
| `components/analytics/SessionWidgets.tsx:47,60,99,198` | inline: session breakdown (4 buckets), hourly breakdown + ranking data (SAST hour via `lib/timeUtils.ts:111`) |
| `components/Analytics.tsx:334,348` | uses `calculateStats(trades)`; its `equityData` merges cash transactions + bridge balance — **excluded** (not trade-statistics maths) |

Excluded from Phase 4 (documented, follow-up candidates): `TimeAnalysisMatrixWidget`
(weekday×hour matrix, SAST weekday via `Intl`), `CurrencyStrengthMeter`,
`RevenueMatrixWidget` month buckets, charts/rendering, `disciplineScore`.

Latent legacy bugs found (all **preserved** for parity, logged to telemetry):
1. `statsUtils.ts:32` — `avgWin = grossProfit/wins.length`, but `grossProfit`
   includes positive-PnL BE trades → inflated avg win/expectancy.
2. `statsUtils.ts:199` — expectancy uses win-rate over *all* completed trades
   (BE in denominator) with avgLoss over losses only.
3. `statsUtils.ts:225` — `validRealizedRCount` checks `stopLoss > 0` (price),
   a different predicate from the one feeding `avgRealizedR`.
4. `statsUtils.ts:129` — drawdown peak/equity start at 0, so %-DD vs starting
   balance is unknowable here (the widget computes it separately).
5. `statsUtils.ts:93` — `avgDailyPnL = netProfit/tradingDays`, but daily buckets
   silently drop non-`YYYY-MM-DD` dates (`safeDateKey:10`) while net includes them.
6. `Dashboard.tsx:690` vs `statsUtils.ts:26` — PF `"9.9"` (string, wins/losses
   gross only, Pending in denominator) vs `Infinity`. Ported as two functions.
7. `SessionWidgets.tsx:209` — hourly `stats[hour]` is `undefined` for
   time-only hours 24–99 → TS throws. Rust guards (documented divergence);
   fixtures use valid hours so parity is unaffected.
8. `MomentumStreakWidget.tsx:14` — sorts with `NaN` timestamps directly
   (JS sort treats NaN compare as 0); port uses timestamp `0` fallback
   (`analyticsUtils.ts:10` semantics), stable-equal on valid dates.

Timezone note: `getSastHourFromTrade` defaults to `Africa/Johannesburg`
(`timeUtils.ts:1`, fixed UTC+02:00, no DST). The port implements exactly that
default: time-only → literal hour; naive datetime → literal hour; `Z`/offset
datetime → converted to +02:00. A non-default `setDefaultTimezone()` in TS
would diverge — documented, accepted for Phase 4.

## 2. Target architecture & mapping

Crate `rust/crates/jfx_stats`, pure lib (no I/O, no env config), `#![forbid(unsafe_code)]`,
every file ≤400 LOC (target; <300 actual). Joins the existing workspace;
`cargo test --workspace` must stay green.

| Legacy | Rust |
|---|---|
| `analyticsUtils.ts` | `src/trade.rs::trade_timestamp_ms`, `sort_trades_chronologically`, `is_completed` |
| `trade-calculations.ts` | `src/pnl.rs::get_pip_size`, `calculate_pnl_at_price`, `calculate_pnl`, `calculate_risk_reward`, `get_session_from_time` |
| `statsUtils.ts::calculateStats` | `src/stats.rs::calculate_stats` (single pass + one sort) |
| `Dashboard.tsx` inline | `src/summary.rs::dashboard_summary`, `current_streak`, `equity_curve` |
| `DrawdownOverTimeWidget` inline | `src/summary.rs::drawdown_series_pct` |
| `MomentumStreakWidget` inline | `src/summary.rs::momentum_streaks` |
| `SessionWidgets` inline | `src/session.rs::session_breakdown`, `hourly_breakdown`, `sast_hour_from_time`, `sast_hour_from_trade` |
| (new) | `src/wasm.rs` JSON adapters over the pure API; `rust/wasm/jfxStats.ts` typed wrapper; `rust/parity_stats.sh` + harness |

Input type `TradeInput` (serde) mirrors the needed `Trade` fields
(`types.ts:102`): `pair, assetType, date, time, session, direction, entryPrice,
exitPrice?, stopLoss, takeProfit, lots, contractSize?, result, pnl,
commissions?, fees?, swap?, rr, openTime?, closeTime?, setupId?`. Numbers are
coerced exactly like TS `toFiniteNumber` (non-finite → fallback; numeric
strings accepted through the JSON coercion helpers in `trade.rs`).

Non-finite encoding: serde_json would emit `null` for `Infinity`
(`profitFactor`). The crate emits string sentinels `"__INF__"` /
`"__NEG_INF__"` / `"__NAN__"` for non-finite `f64`s and the TS wrapper revives
them to real `Infinity`/`NaN`, so signatures match TS exactly.

## 3. API ergonomics (before/after)

```ts
// before: components call calculateStats(trades) inside useMemo
const stats = calculateStats(trades); stats.winRate, stats.profitFactor // may be Infinity
```
```ts
// after (later wiring decision — wrapper only, no app edits in Phase 4)
import { calculateStats, type TradeStatsInput } from '../../rust/wasm/jfxStats';
const stats: TradeStats = await calculateStats(trades);
```
Rust native: `jfx_stats::calculate_stats(&[TradeInput]) -> TradeStats`.

## 4. Test & parity strategy

- Unit tests per module (incl. the three `statsUtils.test.ts` cases ported verbatim).
- Doc-tests on public fns; `proptest` invariants in `tests/property.rs`
  (win-rate bounds, net = grossProfit − grossLoss, equity-curve monotonic
  length, no panic on arbitrary strings/numbers).
- **Parity** (`rust/parity_stats.sh`): esbuild-bundle the *original*
  `lib/statsUtils.ts` + `lib/trade-calculations.ts` + `lib/analyticsUtils.ts`
  and run them in Node against the WASM build on shared deterministic
  fixtures (edge cases + seeded pseudo-random sets). Inline component maths
  (Dashboard/streaks/session/hourly/drawdown) is exercised via verbatim
  extracted reference snippets in the harness, labelled as such. Float
  tolerance **1e-9** (abs, with exact equality for non-finite sentinels).
- Benchmark: 10k synthetic trades, TS (bundled originals) vs WASM, best-of-5.

## 5. Benchmarking & PGO plan

4-stage staircase: `legacy_baseline` (bundled TS in Node), `safe_rust`
(native release `calculate_stats` via a bench example), `soa_simd` (the
single-pass SoA-friendly layout — measured, not claimed SIMD),
`pgo_lto` (attempt LLVM PGO; fall back to `-Ctarget-cpu=native` + fat LTO if
`llvm-profdata` version-mismatches, as in Phases 2b/3 — reported honestly).

## 6. Roadmap & open questions

1. Scaffold crate + workspace member; pure modules; wasm JSON adapters.
2. `wasm-pack build --target web` → `pkg/` (gitignored); TS wrapper.
3. Crucible: `cargo test --workspace`, clippy `-D warnings`, `fmt --check` (≤5 heal iterations).
4. Parity harness + 10k benchmark; PGO attempt/fallback.
5. Telemetry story + infographic + this blueprint + `PHASE4-REPORT.md`.

Open questions (not blockers): wire the wrapper into `Analytics.tsx`?
Fix latent bugs 1–5 in TS first or port bugs-and-all? Weekday matrix in Phase 5?
