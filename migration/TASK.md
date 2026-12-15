# Task: Recreate the chart look to match TARGET-GBPUSD-smc.png

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart` (+ tests, CLI, font data), `rust/crates/jfx_api` chart handler/tests, `docs/CHARTS-API.md`, `migration/`. Nothing else (no workflows, secrets, vercel.json, trade endpoints). Analysis only, never place orders.

## Target
`migration/charts/reference/TARGET-GBPUSD-smc.png` is the exact look the user wants. Add a new style `"style": "target"` and make it the **default** (keep `hark` and `classic` selectable). Match it closely:
- Dark background (#0f1115-ish), subtle grid, thin bordered plot area.
- Proportional sans font (like DejaVu Sans; embed a TTF, OFL/permissive license only), NOT the spaced monospace look. Centered title on top, normal letter spacing.
- Price axis on the **left**, 3 decimals for 5-digit pairs (1.305, 1.300…); date axis at bottom with day labels ("08 Dec", "09 Dec"…), gaps (weekends) compressed.
- Green/red candles (teal #26a69a, red #ef5350) with thin wicks.
- Bearish/bullish trendline: dashed yellow/orange (#ffc107), drawn through the lower highs (or higher lows) and **extended into the future** to the right.
- "LH"/"HL" labels in bold amber above/below each swing used.
- Order block / supply zone: translucent red rectangle (green for demand) from the OB candle extending right, with a label inside "H1 supply / OB 1.2905-1.2923".
- BOS: dotted white horizontal line at the broken level with text above "BOS: broke 11 Dec low 1.28972".
- Trade levels as solid horizontal lines starting near the entry bar and running into a right margin, with BOLD UPPERCASE colored text at the right end: "STOP LOSS 1.29320" (red), "SELL LIMIT 1.29050" / "BUY LIMIT …" (blue #42a5f5), "TAKE PROFIT 1.28550" (green). No boxes/chips, no shaded risk/reward area.
- Legend box top-right with the trendline entry ("Bearish trendline (lower highs)").
- Small white "now <last close> (new low <x>)" note near the last candle (use new high for uptrends).
- Empty right margin ~25% of the width for the projected trendline and level labels.
- Keep no-overlap: labels must not touch each other or candles' last bar region text; nudge if needed.
- No legend panel/numbered markers under the chart.

## Detection
Use the existing SMC detector (`method: smc` default for this style) to pick swings, trendline, OB, BOS and trade; text comes from the analysis. Reasons stay in the JSON `analysis`.

## Test (2 images)
- Render `migration/charts/live-GBPUSD.json` (sell or whatever the detector finds) → `migration/charts/target-GBPUSD.png`
- Render `migration/charts/live-EURUSD.json` → `migration/charts/target-EURUSD.png`
- Size 1540x825. Open both next to the TARGET image and iterate until they look like the same chart family. `git add -f` both.
- Tests: default style is `target`; trend line extends past last bar; trade labels are uppercase and right-aligned in the margin; no-overlap test passes for both.
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` in `rust/` pass.
- Append "Target style" to `migration/CHARTS-REPORT.md` with test summary and what the detector found for each pair.
