# Task: Polish jfx_chart so it matches the reference chart

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart`, `rust/crates/jfx_api/src/handlers/charts.rs`, their tests, `docs/CHARTS-API.md`, and `migration/`. No new Vercel function, no secrets, no workflows, no MODEL/VARIANT, no trade/write endpoints.

## Look at these images first
- `migration/charts/reference-hark-GBPUSD.png` = the target look (clean SMC chart drawn with matplotlib).
- `migration/charts/before-EURUSD.png`, `before-XAUUSD.png` = current output from live candles with specs `migration/charts/t-EURUSD.json` / `t-XAUUSD.json` and bars `live-EURUSD.json` / `live-XAUUSD.json`.

## Fix
1. Title: no overlap. Title top-left; the "BOS down · trend down" status goes on its own line under the title or as a small chip top-left inside the plot, never under the title text.
2. Level labels (Entry/SL/TP/hline/BOS/Trend/zone): fully readable, never clipped and never drawn over the price-axis numbers. Reserve a right margin wide enough for the longest label + price; stack labels vertically when they would collide (min gap ~ label height). Prices formatted with symbol-aware decimals (5 for FX, 3 for JPY pairs, 2 for XAU/indices), no stray characters.
3. Swing tags: by default only label the swings that matter, like the reference: the last 3 lower highs (downtrend) or higher lows (uptrend) plus the swing that was broken. Add `"swingLabels": "key"|"all"|"none"` (default `key`). Bigger fractal default for auto (lookback 5 on H1) so noise isn't tagged.
4. Zones: when `fromTime` is absent and `auto` is on, start the zone at the candle that formed the matched swing and extend right; otherwise full width is OK. Auto mode should add its own supply zone (downtrend: body-to-high of the last lower-high candle) / demand zone (uptrend) like the reference, toggle `"autoZone": true` default.
5. Trade annotation: entry/SL/TP lines start at the trade's `time` (or last ~25% of the chart if none) and extend right, with the risk (red) and reward (green) boxes only over that span, not the whole width. Label: `Entry 1.07750`, `SL 1.07970 (22.0 pips)`, `TP 1.07310 (44.0 pips) 1:2.00R`.
6. Trendline: through the detected points, extended only a few bars past the last point, labeled at its end inside the plot.
7. BOS: dashed horizontal line from the broken swing to the break candle (not full width), label "BOS" at the break.
8. Keep everything else (API contract, auth, auto JSON). Add the new fields to docs.

## Test (must pass)
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` in `rust/`, plus `npm run gate` if present. Add tests: label rectangles never overlap each other or the axis area; label text contains no non-ASCII/garbage chars; `swingLabels:key` labels ≤ 4 swings.
- Re-render with the CLI from `rust/`: `t-EURUSD.json` + `live-EURUSD.json` → `migration/charts/after-EURUSD.png`, same for XAUUSD. Open them and compare against the reference; iterate until they look like it. Force-add the two PNGs (`git add -f`) so they are committed.

## Report
Update `migration/CHARTS-REPORT.md` with a "Polish pass" section: what changed, cargo test summary, and the CLI commands.
