# Task: Port Hark's reference chart script into jfx_chart (match it exactly)

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart`, `rust/crates/jfx_api/src/handlers/charts.rs`, their tests, `docs/CHARTS-API.md`, `migration/`. No new Vercel function, no secrets, workflows, MODEL/VARIANT, or trade/write endpoints.

## Reference (the user picked this look)
- `migration/charts/reference/hark_chart.py` = the algorithm + layout to copy (matplotlib).
- `migration/charts/reference/EURUSD-hark.png`, `XAUUSD-hark.png` = target output. Made with:
  `python3 hark_chart.py EURUSD migration/charts/live-EURUSD.json out.png 1.0775 1.0797 1.0731 "<title>" 5 0.0001` and `XAUUSD ... 3712 3750 3636 "<title>" 2 0.1`.

## Port these behaviours into the Rust renderer as the new default style ("style":"hark", keep old as "classic")
1. Show only the last 110 bars (`count` still caps loading); fractal lookback 3.
2. Lower highs: walk back from the newest swing high, keep each older high that is higher, stop at 3 → label LH1, LH2, LH3 (mirror for uptrend: higher lows HL1..3 when the newest swing structure is up). No other swing tags.
3. Trendline from LH1 to LH3 extended to min(n+3, LH3+12) bars, lavender.
4. BOS: newest swing low after LH1 that a later close broke; orange dashed line from that swing to break+3 bars, label "BOS <price>".
5. Supply zone: body-top to high of the LH3 candle, from LH3 to the right edge, red alpha 0.18, label "Supply".
6. Trade: risk/reward boxes and lines from n-18 to n+8 bars; labels at the right end in bordered chips: "Entry X", "SL X (N pips)", "TP X (N pips)  1:R.R" (pip = 0.0001 FX, 0.01 JPY, 0.1 XAU, 1 indices).
7. Layout: price axis on the right hugging the plot (no empty gap), x-limit e+16 so labels fit, bold title top-left, subtitle "H1 · times UTC · Hark analysis, not advice", date ticks every 18 bars "DD Mon HH:MM", same colours as the script (bg #0d1117, panel #131a24, grid #222b38, up #26a69a, down #ef5350).
8. Return the same `detected` JSON (lower_highs, bos, zone) in format=json.

## Test (must pass)
- `cargo test --workspace`, `cargo clippy --workspace -- -D warnings` in `rust/`; `npm run gate` if present.
- Add tests: on `live-EURUSD.json` (last 110 bars) detection gives LH prices [1.085, 1.07958, 1.07905] and BOS 1.07757; on `live-XAUUSD.json` LH [3831.66, 3747.71, 3716.18] and BOS 3683.43 (same as the Python script).
- Render with the CLI using specs `t-EURUSD.json` / `t-XAUUSD.json` (drop their manual zones) to `migration/charts/port-EURUSD.png`, `port-XAUUSD.png`; open them next to the reference PNGs and iterate until they look the same. `git add -f` the PNGs.

## Report
Add a "Hark-style port" section to `migration/CHARTS-REPORT.md`: changes, test summary, CLI commands.
