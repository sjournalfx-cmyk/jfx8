# Task: Remove the reasons legend from the chart image

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart` (+ tests, CLI), `rust/crates/jfx_api` chart handler/tests, `docs/CHARTS-API.md`, `migration/`. Nothing else.

The user does NOT want text under the candlestick canvas. Change:
1. Remove the legend/reasons panel below the plot by default. The plot uses the full image height again (as in `port-EURUSD.png`).
2. Remove the numbered circle markers (①②…) from the chart by default too (they mean nothing without the legend). Keep the normal labels (LH, BOS, Supply/OB, Entry/SL/TP chips, trendline).
3. Keep the full reasons in the JSON `analysis` (route response + CLI `--explain`) unchanged — that is where agents read them.
4. Add an opt-in spec flag `"legend": true` that restores markers + panel. Default false.
5. Keep the no-overlap guarantees and test.

## Test
- Re-render `migration/charts/pa-GBPUSD.png` and `smc-USDJPY.png` from the existing specs/fixtures (no legend). Open them and confirm no text below the plot and no numbered markers. `git add -f`.
- Test: default render has no legend area (plot bottom == old layout) and `legend: true` adds it.
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` in `rust/` pass.
- Append "Legend off by default" to `migration/CHARTS-REPORT.md`.
