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

## Hark-style port

Ported `migration/charts/reference/hark_chart.py` (the script that made
`reference/EURUSD-hark.png` / `reference/XAUUSD-hark.png`) into the Rust
renderer as the new default style `"style": "hark"`; the previous
renderer is kept verbatim as `"style": "classic"`. Scope stayed inside
`rust/crates/jfx_chart`, `rust/crates/jfx_api/src/handlers/charts.rs`,
their tests, `docs/CHARTS-API.md` and `migration/` — no new Vercel
function, secrets, workflows, `MODEL`/`VARIANT` or trade/write
endpoints touched.

Changes (`jfx_chart` `src/lib.rs` / `src/render.rs`):

1. **`ChartStyle` (`hark` default / `classic`)** — parsed from spec
   `"style"` (POST body, CLI spec) and GET `?style=`; invalid values
   are `400 invalid_spec`. `ChartSpec::effective_lookback` is 3 in hark
   style regardless of timeframe (explicit `lookback` still wins);
   classic keeps 5-on-H1 / 3-elsewhere.
2. **Last 110 bars** — `render_with_detected` slices to the last 110
   bars for detection and drawing in hark style (`count` still caps
   loading in the handler). Hark canvas default is 1320×770 (the
   reference figure size: 12×7in @110dpi); explicit `width`/`height`
   are still honoured.
3. **Hark detection** (`detect_hark`, tie-counting fractal swings,
   lookback 3): lower highs by walking back from the newest swing high
   keeping each older higher high, stop at 3 → `LH1..LH3` (mirrored
   `HL1..HL3` when the valid higher-low tail wins / ties go to the
   later newest point); BOS = newest swing low after `LH1` later
   closed below (mirrored up); supply zone = body-top→high of the
   `LH3` candle (demand mirrored). `Detected` gains `lower_highs`,
   `higher_lows` and `zone` (classic `detect` populates them from its
   trend/`auto_zone`), so `format=json` returns
   `detected.lower_highs` / `detected.bos` / `detected.zone` plus
   top-level `style` and `bars_shown` (`bars_used` remains the loaded
   count).
4. **Hark renderer** (`draw_hark`, classic `draw_classic` untouched):
   reference palette (`#0d1117` bg, `#131a24` panel, `#222b38` grid,
   `#c9d1d9` text, `#26a69a`/`#ef5350` candles); price axis right
   hugging the plot; x-domain `-1 .. e+16` with `e = n+8` so the right
   extension holds the labels; 5% price padding including trade
   entry/SL/TP; bold title top-left, subtitle
   `H1 - times UTC - Hark analysis, not advice` (the bitmap font has
   no `·` glyph, so it renders as `-`); date ticks every 18 bars
   `DD Mon HH:MM`; lavender (`#b39ddb`) trendline `LH1→LH3` extended
   to `min(n+3, LH3+12)`; `LH1..3` bold orange tags only; orange
   (`#ff9800`) dashed BOS segment swing→break+3 labelled
   `BOS <price>`; supply zone alpha 0.18 from the `LH3` candle
   (`Supply` label offset +3 bars so it clears the `LH3` tag in the
   bitmap font); trade risk/reward boxes + lines `n-18..n+8` with
   bordered chips `Entry X` / `SL X (N pips)` /
   `TP X (N pips)  1:R.R` (`trade_label_texts_hark`: integer pips —
   FX 0.0001, JPY 0.01, XAU 0.1, indices 1 — and one-decimal R). A
   price-tick label that would fall under a trade chip is skipped
   rather than half-covered (the mono bitmap chips are wider than
   matplotlib's proportional text).

Tests (`jfx_chart/tests/chart.rs` + lib unit tests; new):

- `hark_detection_matches_python_on_live_eurusd`: last 110 bars of
  `live-EURUSD.json` → LH prices `[1.085, 1.07958, 1.07905]`
  (`LH1..LH3`), BOS `down` at `1.07757`, supply zone
  `1.07857–1.07905`; serialized `lower_highs`/`bos`/`zone` keys.
- `hark_detection_matches_python_on_live_xauusd`: LH
  `[3831.66, 3747.71, 3716.18]`, BOS `3683.43`, supply
  `3709.85–3716.18` (identical to the Python script's output).
- `hark_render_uses_last_110_and_t_specs`: renders both `t-*.json`
  specs (manual zones dropped, trade annotation kept) over the full
  149-bar live files → 1320×770 PNGs, style `hark`, lookback 3.
- `hark_trade_labels_integer_pips` (unit): EUR `22 pips`/`44 pips`/
  `1:2.0R`, XAU `380`/`760`, JPY pip 0.01. Classic expectations in the
  pre-existing tests were pinned with `"style": "classic"`.

Test summary (in `rust/`):

```text
$ cargo test -p jfx_chart
lib: 10 passed; tests/chart.rs: 12 passed (was 9 + 8; +5 new)

$ cargo test -p jfx_api --test routes_charts
8 passed

$ cargo test --workspace
passed=252 failed=0

$ cargo clippy --workspace -- -D warnings
Finished dev profile (exit 0; also clean with --all-targets for
jfx_chart/jfx_api)

$ npm run gate
npm error Missing script: "gate" (still no such script in package.json)
```

CLI renders (specs `t-EURUSD.json` / `t-XAUUSD.json` with their manual
zone annotations dropped — the hark supply zone replaces them — plus
`"style": "hark"`):

```bash
# from rust/
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-EURUSD.json \
  --bars ../migration/charts/live-EURUSD.json \
  --out  ../migration/charts/port-EURUSD.png
# ok, 91442 bytes, bars_used 149 (110 shown);
# LH [1.085, 1.07958, 1.07905], BOS down 1.07757, zone supply 1.07857-1.07905

cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-XAUUSD.json \
  --bars ../migration/charts/live-XAUUSD.json \
  --out  ../migration/charts/port-XAUUSD.png
# ok, 94051 bytes, bars_used 149 (110 shown);
# LH [3831.66, 3747.71, 3716.18], BOS down 3683.43, zone supply 3709.85-3716.18

git add -f migration/charts/port-EURUSD.png migration/charts/port-XAUUSD.png
```

`port-*.png` were opened next to `reference/*-hark.png` and iterated
(candle/trendline/BOS/zone/trade-box placement, chip labels, tick
steps 0.0025 / 50, date ticks all match; remaining differences are the
embedded mono bitmap font — wider title/chips, `-` for `·` — and one
suppressed price-tick label per chart where a chip sits on it).


## Label fix

Fixed the two hark-style label collisions (`rust/crates/jfx_chart`
only):

1. **Chips vs price axis** — tick numbers moved to `x1 + 10` and trade
   chips now end by `x1 - 2` (fully inside the plot, 12 px before the
   first axis number, >= 8 px required). When the widest chip
   (`TP … 1:2.0R`, 262 px EUR / 271 px XAU in the mono bitmap font)
   does not fit the script's 16-bar right extension at `e + 0.5`, the
   x domain is widened so the whole chip column fits; on a canvas too
   narrow for that, chips right-align to the same limit. Chips also
   stack vertically (`stack_label_rects`) so Entry/SL/TP never overlap
   each other.
2. **In-plot labels vs chips/each other** — new shared planner
   (`plan_hark`, also exposed as `jfx_chart::hark_label_layout` /
   `PlottedLabel` / `resolve_label_rect`): swing tags, Supply/Demand,
   BOS, manual trendline and marker labels are placed closest-first
   (vertical nudge above/below their line preferred, then left of the
   line end / clear of the obstacle) against the chips and already
   placed labels. On EURUSD the `BOS 1.07757` label, level with
   `Entry 1.07750`, now sits above its dashed line, clear of the Entry
   chip. Date tick labels that would touch a neighbour are skipped
   (grid lines stay). Detection, API contract and classic style are
   unchanged.

Tests added: `hark_live_labels_never_collide_or_cover_axis`
(both live fixtures + `t-*.json` specs minus manual zones: renders
1320x770, asserts Entry/SL/`TP … 1:2.0R`/BOS/Supply/LH1..LH3 present,
no two label rects intersect, no label rect intersects the price-axis
label area, every label inside the plot, every trade chip >= 8 px
before the axis numbers) and a `resolve_label_rect` unit test.

```text
$ cargo test --workspace             (in rust/)
suites=33 passed=254 failed=0        (was 252; +2 new)
  jfx_chart lib:        11 passed    (+1 resolve_label_rect unit test)
  jfx_chart tests/chart.rs: 13 passed (+1 live label-collision test)

$ cargo clippy --workspace -- -D warnings
    Finished dev profile            (exit 0; also clean with --all-targets for jfx_chart)
```

Re-rendered with the CLI from `rust/` and force-added:

```bash
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-EURUSD.json \
  --bars ../migration/charts/live-EURUSD.json \
  --out  ../migration/charts/port-EURUSD.png   # 89835 bytes, 149 bars

cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/t-XAUUSD.json \
  --bars ../migration/charts/live-XAUUSD.json \
  --out  ../migration/charts/port-XAUUSD.png   # 93091 bytes, 149 bars

git add -f migration/charts/port-EURUSD.png migration/charts/port-XAUUSD.png
```

Both PNGs were opened next to `reference/*-hark.png` and iterated:
all chips (incl. `TP … 1:2.0R`) sit fully inside the plot with a clear
gap before the axis numbers, nothing is drawn over the numbers, and
the EURUSD BOS label no longer runs into the Entry chip.

## Explained analysis — Price Action vs SMC

Branch `rust-migration`. Every object the engine draws now carries a
data-backed reason citing the actual bars (UTC time + price), and the
trade direction is justified bar by bar. Scope stayed inside
`rust/crates/jfx_chart` (+ tests, CLI), the `jfx_api` chart route,
`docs/CHARTS-API.md` and `migration/`. Analysis only — nothing places
orders. No levels are hard-coded anywhere: the detector finds them.

### What changed

1. **`"method"` on the spec** (`AnalysisMethod` in
   `rust/crates/jfx_chart/src/analysis.rs`, wired through
   `ChartSpec::from_json_value`, the GET query parser and the CLI):
   `"price_action"`, `"smc"`, or absent. Absent keeps the previous
   behaviour exactly (legacy `smc_lite`: the hark overlays are explained
   in JSON but rendering is unchanged and no trade is proposed).
   Invalid values are `400 invalid_spec`.
2. **`analysis` in responses** — `format: "json"` and CLI `--explain`
   return `{method, bias, bias_reason, objects[{id, kind, prices,
   bar_times, reason, short_reason}], trade|null (+ no_trade_reason when
   null), invalidation}`. `render_with_analysis` is the new entry point;
   `render_with_detected` keeps its signature.
3. **Price-action rules** — fractal swings (configurable lookback,
   default 3 in hark style); trend proven by HH/HL up, LH/LL down, or
   resumed when a monotonic tail breaks the opposite side's last extreme
   (the proving swings and the break bar are cited in `bias_reason`);
   trendline only through ≥ 2 trend-side swings of the last tail pair,
   flagged `unconfirmed` unless a third swing lies on the line, with
   post-point violations counted and cited; S/R from swing clusters with
   ≥ 2 reactions (all cited, broken levels flagged); trigger = most
   recent pin bar / engulfing / inside-bar break at a level or the
   trendline in the last 30 bars; trades with-trend only, SL beyond the
   invalidating swing, TP at the next opposite level, min 1:1.5 RR.
4. **SMC rules** — `classify_breaks` walks lagged-confirmed swings:
   continuation breaks are BOS, the first break against the prior trend
   is CHoCH (broken swing + closing bar cited). `pick_order_block`
   takes the **last opposite-colour candle before the impulsive leg**
   (zone = body→wick), valid only if the leg left a matching FVG after
   it and no post-break close mitigated it; rejected nearer candidates
   are named in the reason. FVGs are 3-candle gaps (fills judged against
   later bars). Liquidity = most recent equal-highs/lows pair (≤ 2 pips)
   or a swept swing. The dealing range is the leg origin swing to the
   break-bar extreme; buys only < 50% (discount), sells only > 50%
   (premium). Trade: entry at the OB near edge, SL beyond the OB far
   edge (+2 pips), TP at the nearest unbroken opposite swing, min 1:2.
5. **Rendering** — for the full methods the hark renderer draws numbered
   badges (amber discs, collision-resolved against chips/labels via the
   existing plan) on every analysed object, draws the object shapes from
   the analysis itself (zones, levels, analysed trendline/BOS, dealing
   range), injects the analysed trade as the usual hark trade box, and
   adds a legend panel under the plot (`id → short_reason`, ≤ 90 chars;
   full text stays in JSON). The hark look and the no-overlap guarantees
   from the label-fix pass are preserved (badges are part of
   `hark_label_layout`).

### USDJPY scaling bug (evidence, not fixed here)

`migration/charts/live-USDJPY.json` carries `"digits": 3` and bars such
as `open 16049.9 … close 16179.3` — exactly 100× a real USDJPY quote
(~160.499 … 161.793). GBPUSD/EURUSD (digits 5) in the same capture are
correctly scaled. Mechanism: `api/_lib/candlesHandler.ts:267-274`
divides trendbar integers by `10^digits`, on the stated assumption that
cTrader scales prices by the symbol's digits; the Rust harvester
documents the opposite (`rust/crates/jfx_api/src/harvest.rs:64-66`:
prices arrive scaled by 10^5 fixed, `digits` is display rounding only,
"note `candlesHandler.ts` uses 10^digits instead"). With raw prices at
10^5 scale, dividing by 10^3 for a JPY pair (digits 3) inflates every
price by exactly 100×; digits-5 pairs are unaffected. Per the task, the
endpoint is **not** changed here: the fixture loader divides this one
file by 100 (`--scale 0.01` on the CLI; the tests scale in their loader)
and the bug is recorded here for a follow-up fix.

### Live test — GBPUSD, `price_action`

Spec `migration/charts/pa-GBPUSD-spec.json`, bars
`migration/charts/live-GBPUSD.json` (last 110 shown, lookback 3).
Outputs: `migration/charts/explain-GBPUSD.json`,
`migration/charts/pa-GBPUSD.png` (1320×950, opened and iterated).

**Bias: sell.** "Lower-highs tail LH 1.29273 (13 Dec 22:00), LH 1.29230
(14 Dec 05:00), LH 1.28912 (14 Dec 14:00) with higher lows …, then the
last HL 1.29051 (14 Dec 02:00) was broken by the close 1.28913
(14 Dec 07:00)" — the downtrend resumes on that break.

Objects (numbered on the chart):

1. `trendline` 1.29230 (14 Dec 05:00) → 1.28912 (14 Dec 14:00) through
   the last two LH swings; **unconfirmed** (no third touch on the line),
   no violations after the second point.
2. `resistance` 1.29273 — 3 reactions: 1.29293 (10 Dec 22:00), 1.29273
   (13 Dec 22:00), 1.29230 (14 Dec 05:00).
3. `support` 1.29001 — 3 reactions (10 Dec 21:00, 11 Dec 04:00, 11 Dec
   17:00), already broken by the last close 1.28503 (14 Dec 18:00), now
   overhead.
4. `swing_high` LH 1.29230 (14 Dec 05:00); 5. `swing_high` LH 1.28912
   (14 Dec 14:00) — the trendline points (fractal, lookback 3).
6. `swing_low` HL 1.29051 (14 Dec 02:00) broken by close 1.28913
   (14 Dec 07:00) — the resuming break.
7. `trigger` — bearish engulfing at the trendline: bar 14 Dec 14:00
   (open 1.28826, high 1.28912, low 1.28607, close 1.28655).

**Trade: null.** The engulfing trigger exists, but there is no support
level below its close (1.28655) left to target — the nearest support
cluster sits at 1.29001, above the entry — so RR cannot reach 1.5.
`no_trade_reason` states exactly that, citing the trigger close. A
valid no-setup result, not a missing analysis.

### Live test — USDJPY, `smc` (prices ÷100 in the loader only)

Spec `migration/charts/smc-USDJPY-spec.json`, bars
`migration/charts/live-USDJPY.json` with `--scale 0.01`. Outputs:
`migration/charts/explain-USDJPY.json`,
`migration/charts/smc-USDJPY.png` (1320×950, opened and iterated).

**Bias: buy.** "BOS up: bar 14 Dec 05:00 closed 161.575 through high
swing 161.503 (14 Dec 01:00) — continuation: the prior break was also
up (11 Dec 16:00), so this is a BOS, not a reversal."

Objects:

1. `bos` — close 161.575 (14 Dec 05:00) broke swing high 161.503
   (14 Dec 01:00).
2. `order_block` — bullish demand block from the last down candle
   before the impulse, bar 14 Dec 04:00 (open 161.411, high 161.455,
   low 161.352, close 161.405) → zone 161.352..161.405 (body→wick).
   The leg left the FVG below; no bar after the break closed beyond
   161.352, so it is unmitigated (no nearer candidate needed rejecting).
3. `fvg` — bullish 161.455..161.539 from bars 161.455 (14 Dec 04:00),
   161.575 (14 Dec 05:00), 161.539 (14 Dec 06:00); unfilled at the last
   bar.
4. `liquidity` — equal highs 161.721 (10 Dec 15:00) and 161.709
   (11 Dec 04:00), 1.2 pips apart; taken out by the close 161.795
   (14 Dec 08:00).
5. `premium_discount` — entry 161.405 sits at 29% of the dealing range
   161.331..161.589 (origin swing low 161.331, 14 Dec 02:00, to the
   break-bar extreme 161.589, 14 Dec 05:00): discount, so buys allowed.
6. `trade` — see below.

**Trade: buy limit at the OB.** Entry 161.405 (near edge of the block,
bar 14 Dec 04:00), SL 161.332 (2 pips beyond the far edge 161.352;
risk 7 pips — a close below invalidates the block), TP 161.953 (55
pips reward; nearest unbroken opposite swing high, 14 Dec 16:00) =
**1:7.51R**, above the 1:2 SMC minimum. Invalidation: a close beyond
161.352. This is a pullback-into-the-block plan, drawn from the block
bar to the right edge; the last close (161.793, 14 Dec 18:00) has not
reached the TP.

### Tests

New (10):

- Unit (`analysis.rs`): OB picker picks the correct last opposite
  candle on a synthetic series and rejects a mitigated one (falls back
  to the earlier valid block, rejection cited); BOS-up then CHoCH-down
  classification on a synthetic HH/HL series; trendline absent without
  two trend swings (contracting range); every object's reason cites one
  of its bar times and every `short_reason` is ≤ 90 chars; method
  parsing.
- Integration (`tests/chart.rs`): explained PA on live GBPUSD (bias
  sell, trendline ≥ 2 points, `trade: null` from the RR filter, reasons
  cite bars); explained SMC on scaled live USDJPY (bias buy, OB edge
  entry 161.405, RR ≥ 2, live OB pick = bar before the BOS); explained
  badge layout (one badge per object, no overlaps, nothing over the
  axis numbers or outside the plot).
- Route (`routes_charts.rs`): POST `format: json` with
  `"method": "price_action"` returns `analysis` with citing reasons;
  bad method → 400; absent method returns `smc_lite` with `trade: null`.

```text
$ cargo test --workspace             (in rust/)
suites=33 passed=264 failed=0        (was 254; +10 new)

$ cargo clippy --workspace -- -D warnings
    Finished dev profile            (exit 0; also clean with --all-targets)
```

Generated from `rust/` with the CLI, force-added:

```bash
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/pa-GBPUSD-spec.json \
  --bars ../migration/charts/live-GBPUSD.json \
  --out  ../migration/charts/pa-GBPUSD.png \
  --explain ../migration/charts/explain-GBPUSD.json
# sell bias, 7 objects, trade null (RR filter)

cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec ../migration/charts/smc-USDJPY-spec.json \
  --bars ../migration/charts/live-USDJPY.json --scale 0.01 \
  --out  ../migration/charts/smc-USDJPY.png \
  --explain ../migration/charts/explain-USDJPY.json
# buy bias, 6 objects, trade 161.405 / 161.332 / 161.953 = 1:7.51R

git add -f migration/charts/pa-GBPUSD.png migration/charts/smc-USDJPY.png
```

Both PNGs were opened and iterated until clean: numbered badges sit on
their objects without covering the price-axis numbers, the legend panel
under the plot matches the JSON ids, and the hark style (palette,
chips, date ticks) is unchanged. No orders were placed or sized —
analysis only.

## Legend off by default

The reasons legend was removed from the default PNG: there is no text
under the candlestick canvas and no numbered circle markers (①②…) — they
meant nothing without the legend. The plot uses the full image height
again (as in `port-EURUSD.png`); the normal labels (swing tags, BOS,
Supply/Demand, Entry/SL/TP chips, trendline) are unchanged, and the full
reasons stay in the JSON `analysis` (route `format: "json"` + CLI
`--explain`) exactly as before — that is where agents read them.

- **Opt-in flag:** `"legend": true` on the spec (also `?legend=true` on
  GET, mirrored in the CLI via the spec file). Default `false`; invalid
  values are `400 invalid_spec` / parse errors. With it on, the old
  rendering is restored bit-for-bit in layout terms: one numbered amber
  badge per analysed object plus the legend panel under the plot
  (`id → short_reason`, ≤ 90 chars), and the plot bottom shrinks by the
  panel height (capped at 240 px) exactly as before. The flag never
  changes the JSON `analysis` — verified identical with the flag on/off.
- **Code:** `ChartSpec.legend` (default `false`) in
  `rust/crates/jfx_chart/src/lib.rs`; `plan_hark` in
  `render.rs` now reserves the panel + badges only when `spec.legend`
  is set (the explained object shapes and the injected trade plan still
  render whenever `method` is `price_action`/`smc`). GET parser in
  `jfx_api/src/handlers/charts.rs` accepts `legend=true|false`.
- **Tests:** `legend_off_by_default_plot_uses_full_height_and_no_badges`
  (plot bottom == `height - 32` old layout, zero `explain_badge` labels,
  no-overlap guarantees intact, reasons still cite bars);
  `legend_true_restores_badges_and_panel` (one badge per object, panel
  height reserved under the plot); the existing
  `explained_badges_never_overlap_in_layout` now runs with
  `legend: true`; route test
  `charts_legend_flag_parsed_and_analysis_unchanged` (POST parse, 400 on
  non-boolean, `analysis` identical on/off).
- **Re-rendered fixtures** (same specs/bars as above, default = no
  legend): `migration/charts/pa-GBPUSD.png` (7 objects, trade null) and
  `migration/charts/smc-USDJPY.png` (6 objects, buy 1:7.51R), force-added.
  `explain-GBPUSD.json` / `explain-USDJPY.json` are byte-identical to
  before. Verified programmatically (no image viewing in this
  environment): zero legend-panel pixels (`#131a24`) below the date
  labels, zero amber badge pixels in the plot for USDJPY / only the
  swing-tag amber for GBPUSD, plot bottom at `height - 32`; with
  `legend: true` the panel and badges return and the JSON analysis is
  unchanged.

## Target style

New default chart style `"style": "target"` (legacy `"hark"` and `"classic"`
remain selectable). It matches `migration/charts/reference/TARGET-GBPUSD-smc.png`
with an embedded proportional DejaVu Sans / DejaVu Sans Bold font
(`fontdue`; fonts + license under `rust/crates/jfx_chart/fonts/`), a
dark `#0f1115` canvas, left 3-decimal FX price axis, UTC day labels,
centered title, amber dashed SMC trendline extended into the right
margin, bold amber `LH`/`HL` tags, dotted BOS/CHoCH level with
`BOS: broke <day> <low|high> <price>`, translucent supply/demand order
block label (`H1 supply / OB …`), right-margin bold uppercase trade
labels (`STOP LOSS`, `SELL/BUY LIMIT`, `TAKE PROFIT`), top-right legend
and centered `now … (new low/high …)` note. Label placement is shared
with `hark_label_layout` so target labels never overlap each other, the
price-axis numbers, or escape the plot.

Defaults changed accordingly: absent `style` resolves to `target`; absent
`method` resolves to `smc` for target (legacy `smc_lite` for explicit
hark/classic); target defaults to 1540×825 and uses all supplied bars.
Explicit hark/classic specs keep their prior defaults and look. The
fragment `hark_label_layout` now also accepts target specs.

Fixtures rendered from `rust/` with the CLI and force-added:

```bash
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec /tmp/target-gbp.json --bars ../migration/charts/live-GBPUSD.json \
  --out ../migration/charts/target-GBPUSD.png
cargo run -q -p jfx_chart --bin jfx-chart -- \
  --spec /tmp/target-eur.json --bars ../migration/charts/live-EURUSD.json \
  --out ../migration/charts/target-EURUSD.png
git add -f migration/charts/target-GBPUSD.png migration/charts/target-EURUSD.png
```

`target-GBPUSD.png` shows the live GBPUSD detector output (3 LH tags,
BOS 1.29001, sell order block, `now 1.28503 (new low 1.28410)`), and
`target-EURUSD.png` shows the live EURUSD sell plan with uppercase
`STOP LOSS 1.07857`, `SELL LIMIT 1.07822`, `TAKE PROFIT 1.07544` in the
right margin. Tests: `target_style_is_default_and_renders_1540x825`,
`target_layout_live_labels_no_overlap_and_trade_labels_uppercase`,
`target_trendline_extends_into_right_margin`, updated default assertions
in the chart/API route tests, plus `cargo test --workspace` and
`cargo clippy --workspace -- -D warnings` all passing.

### Target style fix (render pass)

Follow-up pass on the target renderer so the OBs, trade plan and trendline
match the reference instead of the earlier thin/empty output:

- **Order blocks** (`target_order_block_zone` in `render.rs`): the analysed
  body-to-wick OB is a single candle and can be ~1 pip. The renderer now
  expands it to at least `0.5×ATR` (satisfying the `0.25×ATR` floor) by
  unioning consecutive same-colour candles, then the surrounding base
  cluster (max 6). Analysis output/`pick_order_block` is unchanged; the
  expansion is render-only.
- **Trade plan** (`target_elements`): the target style now always emits a
  plan when there is a bias and an OB. Entry sits at the OB near edge, SL
  beyond the far edge + `max(0.15×ATR, 2 pips)`, TP at the further of the
  next unbroken opposite swing and 1:2. Explicit trade annotations remain
  the fallback when no OB anchors a plan. This fixes GBPUSD, which had no
  natural opposite swing and previously rendered no trade.
- **Trendline** (`target_major_trend`): built from the major swings only —
  the most extreme origin, the first swing ≥`1.25×ATR` away, and the latest
  swing beyond it (cap 3) — instead of the last tiny wiggles. Its projected
  end at `(n-1)×1.15` is added to the price range so a steep line stays in
  the plot with 6% headroom.
- **Date axis** (`plan_target`): one label per UTC day placed at the
  day-span midpoint, a partial leading day (<18 bars) is dropped, tiny days
  (<4 bars) skipped, and labels that would crowd their neighbour (gap
  <10px) are skipped. Labels now read `07 Dec`…`14 Dec` without crowding.
- **OB fill**: alpha `0.22` with 1px top/bottom borders at alpha `0.6`, so
  the box is clearly visible but the candles and in-box label stay legible.

Regenerated fixtures (1540×825, byte-identical to the pass output):

| Pair | Bias | OB box | Entry | Stop | Target |
|---|---|---|---|---|---|
| GBPUSD | sell | 1.29124–1.2923 | 1.29124 | 1.29255 | 1.28862 (1:2) |
| EURUSD | sell | 1.07782–1.07874 | 1.07782 | 1.07894 | 1.07544 |

Verification: `cargo test --workspace` and
`cargo clippy --workspace -- -D warnings` pass. New unit tests
`target_order_block_zone_reaches_atr_floor`,
`target_major_trend_picks_origin_mid_and_latest`,
`target_atr_matches_average_true_range`; the integration test
`target_layout_live_labels_no_overlap_and_trade_labels_uppercase` now
expects GBPUSD `Some(true)` as well.

## Pre-merge fixes

1. **EURUSD target label overlap** — collision-aware placement now keeps
   ≥6 px between all target labels, and treats the rendered OB/supply-demand
   box as an obstacle. `HarkLabelLayout`/`TargetPlan` expose `zone_rect`;
   target trade labels, zone labels, swing/BOS/`now` labels and level labels
   all use the 6 px gap, with the BOS label moving clear of the OB box.
   `migration/charts/target-EURUSD.png` was re-rendered (1540×825).
   Tests: `target_layout_live_labels_no_overlap_and_trade_labels_uppercase`
   now asserts pairwise gap ≥6 px and no non-zone label intersects the OB
   box; `jfx_chart` integration suite 22 passing.

2. **USDJPY candles ×100** — verified/covered the fixed 1/100000 cTrader
   trendbar scale in `harvest::decode_trendbars` (round to symbol `digits`
   only after scaling). Added `decode_trendbars_uses_fixed_100000_scale_for_all_symbols`
   covering USDJPY digits 3 (`~161.793`) and XAUUSD digits 2 (`3720.05`);
   existing EURUSD digits 5 coverage remains unchanged. Re-rendered
   `migration/charts/smc-USDJPY.png` from the corrected live fixture with
   `--scale 0.01`.

3. **Bias wording** — added `lows_phrase`/`highs_phrase` helpers so sell
   bias says `with lower lows`/`with lows` and buy bias says
   `with higher highs`/`with highs` based on actual sequence direction.
   Updated `explain-GBPUSD.json`, added `explain-EURUSD.json`, and added
   `bias_sequence_phrases_follow_direction` plus
   `explained_price_action_fixtures_use_directional_bias_wording` (asserts
   both explain fixtures match generated output and never use the wrong
   directional phrase).

4. **Rust harvest tick 500** — wired the production orchestrator through
   `Upstream::harvest_tick_with`: overlap guard → service session mint with
   rotated-token persistence → claim/seed queue → fetch/merge/cap/store
   series → mark job/remaining summary. Handler now prevalidates service
   config and returns 503 with a clear message before any broker call when
   config is missing. Added mock tests `harvest_tick_fetches_merges_and_stores_series`,
   `harvest_tick_overlap_guard_skips_mint`, and route test
   `harvest_missing_service_config_returns_503_not_500`.

Verification: `cargo test --workspace` passes (workspace suites incl.
`jfx_api` lib 39 + `routes_a` 10, `jfx_chart` lib 21 + integration 22) and
`cargo clippy --workspace -- -D warnings` passes clean.

## Live candles wired

The Rust `ReqwestUpstream` no longer stubs the live candle path. A new
`ctrader_live` module reuses the harvester/WS building blocks so
`GET /api/ctrader/candles` and chart rendering without inline `bars` read
the caller's own broker account:

- **Connection** — `load_ctrader_connection` now resolves the user's grant
  through the existing lease-guarded `load_user_ctrader_access_token`
  (cached access token served while valid; a mint takes the 30s lease,
  persists the rotated pair, and releases it). When the stored default
  account id is missing it lists accounts by token and picks a same-host
  account, so `agent_candles` always receives a real `accountId`.
- **Symbols** — opens an account-authenticated session (2100/2102), sends
  `SYMBOLS_LIST_REQ` (2114), and returns `{symbolId, symbolName, digits}`;
  `ctrader_symbols` now takes the resolved access token.
- **Candles** — `CtraderCandlesRequest` carries the access token; the
  request opens the real WS session and calls the harvester's
  `fetch_trendbars` (2137) + `decode_trendbars`, which uses the fixed
  `1/100000` scale and rounds to `digits` only afterwards. USDJPY H1 raw
  `16180500` → `161.805` (not the TS `16180.5`), EURUSD raw `107616` →
  `1.07616`, XAUUSD → `3720.05`. Charts (`load_bars`) and the candles
  handler share this exact path, including the bounded empty-bars retry.
- **Timeouts/errors** — session open is bounded (25s), sends (30s), token
  mint and persistence (25s); broker `ERROR_RES` becomes a normal `Err`
  surfaced as the TS-shaped JSON error (`{error: …}`), never a panic.
- **Entrypoint** — `ReqwestUpstream::new` defaults its cTrader OAuth
  credentials from `CTRADER_CLIENT_ID` / `CTRADER_CLIENT_SECRET` (with
  `with_ctrader`/`with_broker` overrides), so the existing Vercel
  `api/rs.rs` entrypoint needs no change. No TS `api/` file, workflow,
  secret, `vercel.json`, or Supabase schema was touched, and no order
  calls were added; every test uses `MockUpstream`/`MockCtraderBroker`.
- **Docs** — `rust/LIVE-TEST.md` adds copy-paste curl checks for a Vercel
  preview using an `X-API-Key` (placeholders only, no key values).

New tests (all mock broker/session, no network): 7 in
`ctrader_live` (`usdjpy_digits3_decodes_fixed_scale_to_161_805`,
`eurusd_digits5_decodes_raw_107616_to_1_07616`,
`xauusd_digits2_decodes_to_3720_05`,
`symbols_returns_ids_names_and_digits`,
`load_connection_resolves_missing_default_account`,
`load_connection_returns_none_without_grant`,
`broker_error_is_clear_err_not_panic`) plus the route test
`agent_candles_broker_error_is_json_not_panic`. The existing
`agent_candles_empty_retry_succeeds_once` continues to cover the retry.

Verification: `cargo test --workspace` passes — `jfx_api` lib **46**
(including the 7 new), `parity` 7, `routes_a` 10, `routes_b` **6**,
`routes_charts` 10, `routes_ctrader` 10, `routes_trade` 7,
`routes_trade_actions` 4, doc-tests 1; `jfx_chart` lib 21 + integration
22; other crates unchanged. `cargo clippy --workspace -- -D warnings`
passes clean.
