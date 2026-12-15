# Task: 4 pre-merge fixes (PR #4)

Branch `rust-migration`. Scope: `rust/` crates, `docs/`, `migration/`. Do NOT touch workflows, secrets, vercel.json, Supabase schema, or the TS backend under `api/` (production). Never place, modify or cancel orders; no live trading calls in tests (use mocks).

## 1. EURUSD label overlap (target style)
In `target-EURUSD.png` the "BOS: broke 14 Dec low 1.07757" text sits on top of the OB box/label and next to "SELL LIMIT". Make label placement collision-aware for BOS, OB, "now …", LH/HL and level labels: if a label rect intersects another label, the OB box, or a level label, move it (BOS label below its dotted line, or left of the OB box), keeping ≥ 6 px gap. Add a test that renders `live-EURUSD.json` and asserts no label rects intersect each other or the OB box.

## 2. USDJPY candles ×100 (Rust endpoint)
`/api/ctrader/candles` (Rust: `jfx_api/src/handlers/candles.rs`, `agent_candles.rs`, `ctrader_pt.rs`, plus chart handler) returns USDJPY prices like 16179.3 instead of ~161.793 (digits 3). cTrader trendbars are in 1/100000 units regardless of symbol digits; divide by 100000 and then round to the symbol's `digits` — do not divide by 10^digits. Check every place that converts relative/low/delta prices. Tests with mocks: USDJPY (digits 3) → ~161.793, EURUSD (digits 5) unchanged, XAUUSD (digits 2) → ~3700.xx. Re-render `smc-USDJPY.png` from fixed data if a live fixture is available, else from a corrected fixture.

## 3. Bias wording
`jfx_chart/src/analysis.rs` ~line 802: sell bias says "with higher lows {}" when it means the lows sequence. For sell bias describe lows as "lower lows" when they decline, or "lows" neutrally when mixed; mirror for buy bias ("higher highs"/"highs"). Use the actual sequence direction. Update/add tests on the GBPUSD and EURUSD explain JSON.

## 4. Rust harvest tick always 500
Find why the harvest tick endpoint (`harvest.rs`, `ctrader_harvester.rs`, route in `lib.rs`) always returns 500 and wire it properly so a valid call returns 200 with a summary, and missing config returns a clear 4xx/503 with a message, not a bare 500. Cover with mock tests (no real network).

## Done when
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` pass in `rust/`.
- Re-render `migration/charts/target-GBPUSD.png` and `target-EURUSD.png` (1540x825), `git add -f`.
- Append "Pre-merge fixes" to `migration/CHARTS-REPORT.md`: what changed for each of the 4 and test counts.
