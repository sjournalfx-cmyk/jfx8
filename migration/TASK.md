# Task: Chart render API (annotated candlestick PNG for any agent)

Branch: `rust-migration`. Work only in the Rust backend. Do NOT add a new Vercel function (Hobby 12-function limit): everything goes through the existing `api/rs.rs` + `rust/crates/jfx_api` router. Do not touch secrets, workflows, `migration/MODEL`, `migration/VARIANT`, or any trade/write endpoint. No cTrader live accounts. Never commit keys or tokens.

## Goal
Any agent harness holding a JFX API key can ask the journal to draw a candlestick chart with its own analysis on it (trendlines, zones, levels, entry/SL/TP, labels) and get a PNG back.

## Build
1. New crate `rust/crates/jfx_chart` (pure Rust, no system fonts, no native libs; e.g. `plotters` with the bitmap backend + an embedded TTF via `ab_glyph`, or `tiny-skia` + `fontdue`). Public fn `render(spec: &ChartSpec, bars: &[Bar]) -> Result<Vec<u8>>` returning PNG bytes.
   - Dark theme, green/red candles, price axis right or left, date/time axis in UTC, title.
   - Annotation types: `trendline` (two points {time, price}, optional `extend: true`), `hline` (price, label, color, style solid/dashed/dotted), `zone` (from/to price, optional from time, label, color, opacity), `marker` (time, price, text e.g. "LH", "BOS"), and `trade` ({side: buy|sell, entry, stopLoss, takeProfit}) drawn as labeled Entry/SL/TP lines with R:R in the label.
   - `auto: true` option: detect swing highs/lows (fractal, configurable lookback, default 3), mark HH/HL/LH/LL, mark the latest break of structure (BOS) line, and draw a trendline through the last 2–3 lower highs (downtrend) or higher lows (uptrend). Return what it detected.
   - Labels must not be clipped; leave right-hand margin for level labels.
2. Route `POST /api/charts/render` in `jfx_api`, authenticated with the same JFX API key path as `/api/ctrader/trade` (X-API-Key or Bearer), rate-limited like other key routes. Body:
   `{ "symbol":"GBPUSD", "timeframe":"H1", "count":120, "bars": [optional, {time,open,high,low,close}], "title": "...", "auto": true, "annotations":[...], "format":"png"|"json" }`
   - If `bars` is absent, load them the same way `/api/ctrader/candles` does (reuse that code path, demo account default).
   - `format: png` (default) returns `image/png`; `format: json` returns `{ ok, symbol, timeframe, bars_used, detected: {swings, bos, trend}, image_base64 }`.
   - Validate input (max 1000 bars, max 100 annotations, finite numbers); 400 with a clear error code on bad input.
   - Also accept `GET /api/charts/render?symbol=..&timeframe=..&count=..&auto=true` for a quick auto chart.
   - Add the route to `vercel.json` rewrites only if the existing `/api/:path*` rewrite does not already cover it (it should).
3. CLI binary `jfx-chart` in the same crate: `jfx-chart --spec spec.json --bars bars.json --out chart.png` (bars file may be the raw `/api/ctrader/candles` response with a `bars` array). This lets agents render offline with the same code.
4. Docs: add a section to the public API docs (wherever the existing `/v1` / ctrader API docs live; if none, `docs/CHARTS-API.md`) with a request/response example and every annotation type.

## Test (must pass before you finish)
- Unit tests in `jfx_chart`: render a fixture of 150 synthetic H1 bars (downtrend with a pullback) with every annotation type and `auto: true`; assert PNG magic bytes, image size, and that `auto` finds at least 2 lower highs and a BOS.
- Route tests in `jfx_api` with the existing mock upstream/broker: 401 without key, 400 on bad spec, 200 `image/png` with inline bars, 200 json with `detected`.
- Run `cargo test --workspace` and `cargo clippy --workspace -- -D warnings` (in `rust/` and repo root as the workspace requires) and the existing `npm run gate` if it exists. Fix until green.
- Then build the CLI and render 2 sample charts of popular pairs from fixtures (EURUSD H1 and XAUUSD H1 shaped data you generate) with `auto: true` plus a sample `trade` annotation, saved to `migration/charts/EURUSD-sample.png` and `migration/charts/XAUUSD-sample.png`.

## Report
Write `migration/CHARTS-REPORT.md`: files changed, endpoint contract, test results (paste the cargo test summary), and the CLI command used for the two samples.
