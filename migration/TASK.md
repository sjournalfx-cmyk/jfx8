# Task: Fix target-style render so it truly matches TARGET-GBPUSD-smc.png

Branch: `rust-migration`. Same scope rules as before (only jfx_chart, jfx_api chart handler/tests, docs/CHARTS-API.md, migration/). Analysis only.

Compare `migration/charts/target-GBPUSD.png` and `target-EURUSD.png` with `migration/charts/reference/TARGET-GBPUSD-smc.png`. Fix:

1. **OB zone too thin.** GBPUSD OB is a 1-pip hairline (1.29158-1.29169), EURUSD 1.5 pips. The OB is the full range of the last opposite candle (wick high to body low for supply, wick low to body high for demand) and must be ≥ 0.25×ATR(14) tall; if the single candle is smaller, merge consecutive same-colour candles of that base. Draw as a visible translucent box (like the target, ~15-20 pips on GBPUSD) with the label **inside** the box.
2. **GBPUSD has no trade levels.** The style must always draw a plan when bias exists: entry (SELL/BUY LIMIT) at the OB edge, SL beyond OB + buffer, TP at the next opposite swing/liquidity or 1:2 minimum, whichever is further. Only skip if no OB exists; say so in the report.
3. **Trendline must stay inside the plot.** Clip it to the plot rect; it should end in the right margin (like the target), not run off the bottom past the axis. Pick the trendline through the two/three most significant lower highs that the price respected (the target uses the major swing highs from 09 Dec → 11 Dec → 14 Dec), not the last tiny swings.
4. **Right margin.** Reserve ~20% empty space on the right after the last candle; level lines start at the entry/OB bar and run into the margin; UPPERCASE labels sit at the right end, right-aligned, never overlapping each other (stack with ≥ 14 px spacing, nudging the label only, not the line).
5. **No overlaps:** OB label, BOS label, "now …" note, LH labels and level labels must not touch each other or the trendline text. "now …" note sits just below/right of the last candle inside the plot.
6. Y-axis: pad so all levels (SL, TP) and the trendline end are visible with ≥ 5% headroom.
7. Date axis: drop the stray "04 Dec" label crowding "07 Dec"; one label per day, evenly spaced, no overlap.

Re-render both PNGs (1540x825) from `live-GBPUSD.json` and `live-EURUSD.json`, open them next to the target, iterate until they look the same family. `git add -f`. Tests: OB height ≥ 0.25×ATR, trendline clipped inside plot, level labels non-overlapping. `cargo test --workspace` + `cargo clippy --workspace -- -D warnings` pass. Append "Target style fix" to `migration/CHARTS-REPORT.md` with the levels found for each pair.
