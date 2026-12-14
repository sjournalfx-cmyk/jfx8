# Task: Fix two label collisions in the "hark" chart style

Branch: `rust-migration`. Only touch `rust/crates/jfx_chart` (+ its tests) and `migration/`. Nothing else (no workflows, secrets, MODEL/VARIANT, vercel.json, trade endpoints).

Look at `migration/charts/port-EURUSD.png` and `port-XAUUSD.png` (current) vs `migration/charts/reference/*-hark.png` (target).

1. SL / TP / Entry chips at the right end of the trade overlap the price-axis tick numbers. Move the price axis further right (or end the chips before it) so every chip, including "TP ... 1:2.0R", sits fully inside the plot with a gap of at least 8 px before the axis labels. Nothing may be drawn on top of axis numbers.
2. EURUSD: the "BOS 1.07757" label runs into the "Entry 1.07750" chip because the prices are close. Add collision avoidance for all in-plot labels (BOS, Supply, LH tags, trend label) against the trade chips and each other: if rectangles intersect, nudge the label vertically (above/below its line) or place it left of its line end. Keep it readable and next to its line.

## Test
- Add a test that renders both live fixtures (`live-EURUSD.json`, `live-XAUUSD.json` with `t-*.json` specs minus manual zones) and asserts no two label rectangles intersect and no label rectangle intersects the price-axis label area.
- `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` in `rust/` must pass.
- Re-render `migration/charts/port-EURUSD.png` and `port-XAUUSD.png` with the CLI, open them, iterate until clean, `git add -f` them.
- Append a short "Label fix" note to `migration/CHARTS-REPORT.md` with the test summary.
