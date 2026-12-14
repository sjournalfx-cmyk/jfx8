# CHARTS-REPORT — Chart render API (annotated candlestick PNG for any agent)

Branch: `rust-migration`. Work was confined to the Rust backend: the new
`jfx_chart` crate plugs into the existing `jfx_api` router served by the
single `api/rs.rs` Vercel function. **No new Vercel function was added**
(the existing `/api/:path*` rewrite in `vercel.json` already covers
`/api/charts/render`, so `vercel.json` is untouched), and no secrets,
workflows, `migration/MODEL`, `migration/VARIANT`, or trade/write
endpoints were modified. No live cTrader accounts were touched (all live
paths in tests go through `MockUpstream`/`MockCtraderBroker`).

## Endpoint contract

`POST /api/charts/render` and `GET /api/charts/render` (quick auto chart).

- **Auth:** same JFX API-key path as `/api/ctrader/trade` /
  `/api/ctrader/candles` — `X-API-Key` or `Authorization: Bearer jfx_pat_…`,
  verified with the `trades:read` scope and the per-key RPC rate limiter
  (`verify_api_key(..., enforce_rate_limit=true)` → `429` + `Retry-After: 60`;
  insufficient scope → `403`; missing/bad key → `401`). A verified browser
  session is accepted as fallback for the web UI.
- **Body (POST):** `{symbol, timeframe, count=120, bars?, title?, auto,
  annotations[], format}` — see `docs/CHARTS-API.md` for the full contract,
  every annotation type, the `auto` structure JSON, and the error-code table.
- **Bars absent → live load** through the same upstream seam as
  `/api/ctrader/candles` (`load_ctrader_connection` → `ctrader_symbols` →
  `ctrader_candles`, bounded empty-retry), demo account by default
  (`isDemo`/`accountId`/`symbolId` overridable).
- **Responses:** `format:"png"` (default) → `200 image/png`;
  `format:"json"` → `{ok, symbol, timeframe, bars_used, detected:{swings,
  bos, trend}, image_base64}`. Validation (max 1000 bars, max 100
  annotations, finite numbers, timeframe/format/symbol checks) → `400`
  with `{ok:false, error:<code>, code:<code>, message}`.
- **GET:** `?symbol=..&timeframe=..&count=..&auto=true` (auto defaults on
  for GET), always loads live candles.

Full public docs: **`docs/CHARTS-API.md`**, plus a short section in
`integrations/jfx-journal-agent/README.md`.

## Renderer notes (`rust/crates/jfx_chart`)

- Public API: `render(spec, bars) -> Result<Vec<u8>>` (PNG bytes) and
  `render_with_detected(spec, bars) -> Result<(Vec<u8>, Detected)>`;
  `detect(bars, lookback)` for structure only.
- Pure Rust, no system fonts / native libs: glyphs are an embedded bitmap
  font extracted offline from DejaVu Sans Mono
  (`src/font_data.rs`, 18×28 cells, regular+bold), rasterised into a 2×
  supersampled RGB buffer, box-downsampled and PNG-encoded via `flate2`
  with a hand-rolled CRC32. (The `plotters` bitmap path was tried first and
  rejected: it drags in `fontconfig` via `yeslogic-fontconfig-sys`, which
  fails to build without system packages — the hand rasteriser keeps the
  Vercel build dependency-light and deterministic.)
- Dark theme, green/red candles, price axis right (or left via
  `"priceAxis":"left"`), UTC time axis, price range auto-includes
  annotation prices, labels in chips inside a reserved right-hand margin
  (never clipped; over-long labels fall back to inside-plot chips).
- Annotations: `trendline` (2 points, optional `extend`), `hline`
  (solid/dashed/dotted), `zone` (price band, optional time bounds,
  opacity), `marker` (time/price/text), `trade` (buy/sell entry/SL/TP
  lines + risk/profit shading + `TP … 1:2.00R` label). Flexible field
  aliases (`stopLoss`/`sl`, `takeProfit`/`tp`, `fromPrice`, …) and time
  inputs (seconds / milliseconds / ISO-8601) are accepted; colours accept
  names or `#RRGGBB`.
- `auto`: fractal swing highs/lows (configurable lookback, default 3)
  labelled HH/HL/LH/LL/EQH/EQL, the latest BOS (close through the most
  recent confirmed swing), and a trendline through the last 2–3 lower
  highs (down) or higher lows (up). The detected structure is returned in
  the JSON format response and printed by the CLI.

## CLI

`rust/crates/jfx_chart/src/bin/jfx-chart.rs`:

```bash
cargo build -p jfx_chart --bin jfx-chart   # in rust/
jfx-chart --spec spec.json --bars bars.json --out chart.png
```

The bars file may be a bare array or a `/api/ctrader/candles` response
object with a `bars` array; bars may also live in the spec's own `bars`
field. Detected structure is printed as JSON to stdout.

## Sample charts

Generated fixtures (150 synthetic H1 bars each, EURUSD shaped as a
downtrend with pullbacks, XAUUSD as an uptrend) live in
`migration/charts/` next to their specs; both specs use `"auto": true`
plus a sample `trade` annotation (EURUSD also exercises trendline/hline/
zone/marker). Rendered with:

```bash
# from rust/ (workspace root)
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/EURUSD-spec.json \
  --bars ../migration/charts/EURUSD-H1-bars.json \
  --out  ../migration/charts/EURUSD-sample.png

cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/XAUUSD-spec.json \
  --bars ../migration/charts/XAUUSD-H1-bars.json \
  --out  ../migration/charts/XAUUSD-sample.png
```

Results: `migration/charts/EURUSD-sample.png` (68,694 bytes, 1200×800;
detected 4×LH, BOS **down** through 1.06465, trend **down**) and
`migration/charts/XAUUSD-sample.png` (62,070 bytes, 1200×800; detected
HH/HL swings, BOS **up** through 2749.30, trend **up**
through the last higher lows).

## Files changed

New:

- `rust/crates/jfx_chart/Cargo.toml`, `src/lib.rs` (types, validation,
  swing/BOS/trend detection), `src/render.rs` (rasteriser + PNG encoder),
  `src/font_data.rs` (embedded glyphs), `src/bin/jfx-chart.rs` (CLI),
  `tests/chart.rs` (render tests)
- `rust/crates/jfx_api/src/handlers/charts.rs` (route handler + auth +
  validation + live-candle loading + base64)
- `rust/crates/jfx_api/tests/routes_charts.rs` (route tests)
- `docs/CHARTS-API.md`
- `migration/charts/{EURUSD,XAUUSD}-spec.json`,
  `migration/charts/{EURUSD,XAUUSD}-H1-bars.json`,
  `migration/charts/{EURUSD,XAUUSD}-sample.png`
- `migration/CHARTS-REPORT.md` (this file)

Modified:

- `rust/Cargo.toml` (workspace member `jfx_chart`, `flate2` workspace dep)
- `rust/crates/jfx_api/Cargo.toml` (`jfx_chart` path dependency)
- `rust/crates/jfx_api/src/lib.rs` (route registration),
  `rust/crates/jfx_api/src/handlers/mod.rs` (module)
- `integrations/jfx-journal-agent/README.md` (chart section + docs link)
- `Cargo.lock`, `rust/Cargo.lock` (new `flate2`/`miniz_oxide` pins from
  the added dependencies; no version bumps of existing crates forced)

Untouched (by design): `api/rs.rs` (router reused verbatim),
`vercel.json` (existing `/api/:path*` rewrite covers the new route),
secrets, workflows, `migration/MODEL`, `migration/VARIANT`, all
trade/write endpoints.

## Test results

Required suite — fixture unit tests (150 synthetic H1 bars, downtrend
with pullback, every annotation type + `auto:true`: PNG magic + 1200×800
size, ≥2 lower highs, BOS found) and route tests (401 without key, 403
insufficient scope, 429 rate-limited, 400 bad spec with codes,
200 `image/png` inline bars, 200 JSON with `detected`, bars loaded via
the candles seam on GET):

```text
$ cargo test -p jfx_chart            (in rust/)
     Running unittests src/lib.rs
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
     Running unittests src/bin/jfx-chart.rs
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
     Running tests/chart.rs
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out

$ cargo test -p jfx_api --test routes_charts
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Full workspace and lints:

```text
$ cargo test --workspace             (in rust/)
TOTAL passed=238 failed=0           (summed over all 33 test-result suites)

$ cargo clippy --workspace -- -D warnings
    Finished `dev` profile          (exit 0; also clean with --all-targets)

$ cargo test                        (repo root, Vercel bridge package)
test result: ok. 15 passed; 0 failed   (api/rs.rs rewrite tests; bridge builds with the new route)

$ npm run gate
npm error Missing script: "gate"    (no such script exists in package.json — nothing to run)
```

Bugs caught by the new tests while building (fixed before finishing):
inverted trend-tail collection in `detect_trend` (walking swings
backwards, the monotonicity comparisons were backwards, so a downtrend
was reported as "up" through lower lows) and a too-wiggly synthetic
fixture whose micro-swings produced spurious BOS events (smoothed the
fixture wiggle; the detector itself was correct).

## Not done / notes

- Not deployed: per the task constraints this branch work is uncommitted
  in the working tree for review; no push/deploy was performed and no
  real API key or cTrader account was used.
- Live-bars loading reuses the `Upstream` seam rather than calling the
  HTTP candles handler, so behaviour (auth, symbol resolution, demo
  default, one bounded empty retry) matches `/api/ctrader/candles`
  without duplicating the endpoint.

## Polish pass

Reworked the renderer (`rust/crates/jfx_chart/src/render.rs`, detection in
`src/lib.rs`, GET params in `jfx_api/src/handlers/charts.rs`) to match
`migration/charts/reference-hark-GBPUSD.png`. API contract, auth and the
`auto` JSON shape are unchanged except for the additive fields below;
docs updated in `docs/CHARTS-API.md`.

What changed:

1. **Title/status** — title top-left on its own line; the
   `BOS down - trend down` status (ASCII hyphen, no middle-dot glyph) is
   drawn on the next line underneath, in a taller title block. The two
   can no longer overlap.
2. **Level labels** — Entry/SL/TP/hline chips live in a reserved axis
   margin sized for the longest label plus the longest price number, in
   their own column next to the plot (price numbers in a separate column
   beyond them), so labels are never clipped and never drawn over axis
   numbers. All inside-plot and margin labels pass through
   `stack_label_rects` (new public helper in `jfx_chart`): colliding
   labels stack vertically with a minimum gap of the label height.
   Prices use the new symbol-aware `price_decimals`/`fmt_price` (5 FX,
   3 JPY, 2 XAU/indices/crypto) with no stray characters; all label text
   is sanitised to printable ASCII (`sanitize_label`).
3. **Swing tags** — new `"swingLabels": "key"|"all"|"none"` (default
   `key`, top-level or nested in `auto`, also a GET query param). `key`
   tags only the last 3 trend swings (lower highs / higher lows) plus
   the swing broken by the BOS (≤ 4, `key_swings`/`labelled_swings`);
   detected JSON still lists every swing. Auto default lookback is now
   timeframe-aware: 5 on H1, 3 elsewhere (`auto: {"lookback": n}` and
   top-level `"lookback"` still override).
4. **Zones** — a zone without `fromTime` while `auto` is on now starts
   at the latest swing candle whose extreme lies inside the zone band
   (`matched_swing_time`) and extends right; with `auto` off (or no
   matching swing) it stays full width. Auto mode also draws its own
   zone (`"autoZone": true` default, `detected.auto_zone`): supply =
   body-to-high of the last lower-high candle in a downtrend, demand =
   body-to-low of the last higher-low candle in an uptrend.
5. **Trade annotation** — entry/SL/TP lines start at the trade `time`
   (or the last ~25% of bars when absent) and the red risk / green
   reward boxes cover only that span. Labels are now e.g.
   `Entry 1.07750`, `SL 1.07970 (22.0 pips)`,
   `TP 1.07310 (44.0 pips)  1:2.00R` (`trade_label_texts`; pip sizes:
   JPY 0.01, XAU/XAG 0.1, indices/crypto ≥100 quotes 1.0, FX 0.0001).
6. **Trendline (auto)** — through the detected points only, extended
   just 4 bars past the last point, labelled `Trend` at its end inside
   the plot (user trendlines keep their `extend` semantics).
7. **BOS** — dashed segment from the broken swing to the break candle
   only (previously stretched past the break), labelled `BOS` at the
   break, inside the plot.
8. Everything else (endpoint contract, auth, error codes, auto JSON)
   kept; new fields documented in `docs/CHARTS-API.md`.

New tests: label rectangles never overlap each other or leave the
margin/plot bounds (`stack_label_rects` unit + integration tests with
deliberately colliding levels), generated label text is plain ASCII
(`Entry 1.07750` / `SL 1.07970 (22.0 pips)` / `TP … 1:2.00R`, JPY/XAU
formatting), `swingLabels: "key"` labels ≤ 4 swings, H1 default
lookback 5, auto-zone detection/toggle.

Test results (in `rust/`):

```text
$ cargo test --workspace
suites=33 passed=247 failed=0        (was 238 before this pass; +9 new)
  jfx_chart lib:        9 passed     (5 new polish tests)
  jfx_chart tests/chart.rs: 8 passed (4 new polish tests)

$ cargo clippy --workspace -- -D warnings
    Finished dev profile            (exit 0; also clean with --all-targets)

$ npm run gate
npm error Missing script: "gate"    (still no such script — nothing to run)
```

Re-rendered from `rust/` with the CLI, compared against
`reference-hark-GBPUSD.png` (key LH tags only, short trendline labelled
at its end on EURUSD, BOS segments to the break only, right-side supply
zones, trade boxes only over the last ~25%, margin labels fully
readable beside — never over — the price numbers). XAUUSD with the H1
lookback of 5 detects no monotonic trend tail (its last swing high is
an HH above the prior LH), so no trendline is drawn there; BOS down and
the auto supply zone are still detected.

```bash
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-EURUSD.json \
  --bars ../migration/charts/live-EURUSD.json \
  --out  ../migration/charts/after-EURUSD.png
# ok, 81696 bytes, 149 bars; BOS down, trend down,
# auto_zone supply 1.07914-1.07958 at the last lower high

cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-XAUUSD.json \
  --bars ../migration/charts/live-XAUUSD.json \
  --out  ../migration/charts/after-XAUUSD.png
# ok, 81547 bytes, 149 bars; BOS down, trend none (see above),
# auto_zone supply 3737.18-3740.12 at the last lower high

git add -f migration/charts/after-EURUSD.png migration/charts/after-XAUUSD.png
```

(The `*.png` gitignore rule is bypassed with `-f` for the two
force-added after-images, matching how the `before-*.png` pair is
tracked.)
