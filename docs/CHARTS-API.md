# Chart render API — annotated candlestick PNGs for agents

Ask the journal to draw a candlestick chart with **your** analysis on it
(trendlines, zones, levels, entry/SL/TP, labels) and get a PNG back.
Rendering is pure Rust (`rust/crates/jfx_chart`, embedded bitmap font plus
embedded DejaVu TTF for the target style, no system font/native libs) behind the existing single Vercel function
(`api/rs.rs` → `jfx_api` router) — no new serverless function.

## `POST /api/charts/render`

Auth: same JFX API-key path as `/api/ctrader/trade` and
`/api/ctrader/candles`. Send `X-API-Key: jfx_pat_…` or
`Authorization: Bearer jfx_pat_…` with the **`trades:read`** scope
(`trades:write` also satisfies it). Per-key RPC rate limiting applies
(`429 rate_limited` with `Retry-After: 60`). A verified browser session
also works. No key → `401 missing_api_key` / `invalid_api_key`.

### Request body

```jsonc
{
  "symbol": "GBPUSD",            // required (unless symbolId is used for live bars)
  "timeframe": "H1",             // M1 M5 M15 M30 H1 H4 D1 W1 MN1 (aliases 1H, 4H, …)
  "count": 120,                  // bars to load when "bars" is absent (max 1000)
  "bars": [                      // optional; omit to load live candles
    { "time": 1735689600, "open": 1.2700, "high": 1.2710, "low": 1.2690, "close": 1.2705 }
  ],                             // time: unix seconds (ms and ISO-8601 also accepted)
  "title": "GBPUSD H1 - my plan",
  "style": "target",             // "target" (default) | "hark" | "classic" (legacy renderers)
  "method": "smc",               // "price_action" | "smc" | "smc_lite"; absent = smc for target, smc_lite for hark/classic
  "auto": true,                  // or {"lookback": 5}
  "swingLabels": "key",          // "key" (default) | "all" | "none"
  "autoZone": true,              // draw the auto supply/demand zone (default true)
  "annotations": [ /* … */ ],    // max 100
  "format": "png"                // "png" (default) | "json"
}
```

When `bars` is absent, candles are loaded exactly as
`GET /api/ctrader/candles` does (connected cTrader account, demo by
default; override with `"isDemo": true|false`, `"accountId"`, or
`"symbolId"`). `count` is clamped to 1–1000 (it caps how many bars are
loaded; hark style then shows only the last 110 of them — see below;
target and classic use all loaded bars).

### `"style": "target"` (default), `"hark"`, and `"classic"`

`target` is the default style: a proportional-font (embedded DejaVu Sans /
Sans Bold) SMC chart matching `migration/charts/reference/TARGET-GBPUSD-smc.png`.
`hark` is a port of `migration/charts/reference/hark_chart.py`; `classic`
keeps the previous renderer unchanged (all loaded bars, timeframe
lookback 5 on H1 / 3 else, `swingLabels` modes, margin chip column,
`SL … (22.0 pips)` / `1:2.00R` labels).

Target differences:

- Uses **all supplied bars** and the explained SMC detector by default
  (`method: "smc"`; absent method resolves to `smc` for target,
  `smc_lite` for hark/classic). Canvas defaults to **1540×825**.
- Dark theme `#0f1115` background, subtle grid `#1d1e1e`, `#333` plot
  frame, white centered title, left price axis with **3 decimals for
  5-digit FX pairs**, UTC day labels (`08 Dec`, …) under the plot.
- SMC overlays from `analysis`: amber dashed trendline through the
  **major** swing highs/lows (the most extreme origin, the first swing at
  least `1.25×ATR` away, then the latest beyond it) extended into the right
  margin, bold amber `LH`/`HL` swing tags, dotted white BOS/CHoCH level with
  `BOS: broke <day> <low|high> <price>`, translucent supply/demand order
  block with `H1 supply / OB <low>-<high>` label, and bold uppercase
  right-aligned trade labels in the right margin (`STOP LOSS <price>`,
  `SELL LIMIT`/`BUY LIMIT <price>`, `TAKE PROFIT <price>`). The single
  analysed body-to-wick OB can be thinner than a pip, so the renderer
  expands it to at least `0.5×ATR` by merging neighbouring candles (the
  analysis JSON is unchanged). Grid, labels and levels never overlap the
  price-axis numbers; labels avoid each other. Legend line at top-right
  (`Bearish trendline (lower highs)` / `Bullish trendline (higher lows)`)
  and a centered `now <close> (new low|high <extreme>)` note near the last
  candle.
- A trade plan is **always** drawn when there is a bias and an order block,
  even if the analyser returned no trade: entry at the OB near edge, stop
  beyond the far edge plus `max(0.15×ATR, 2 pips)`, target at the farther of
  the next unbroken opposite swing and 1:2. Explicit annotations (`hline`,
  `zone`, `trendline`, `trade`, …) still work; target uses a `trade`
  annotation only as a fallback when no bias+OB plan exists.

Hark differences:

- Shows only the **last 110 bars**; fractal lookback **3** (explicit
  `"lookback"` / `auto.lookback` still overrides). Canvas defaults to
  1320×770 (the reference figure size) when no `width`/`height` given.
- Tags **only `LH1`–`LH3`** (down structure) or **`HL1`–`HL3`** (up
  structure, mirrored): walk back from the newest swing high/low, keep
  each older extreme that is higher (lows: lower), stop at 3 — older
  swings that break the sequence are skipped, as in the script.
  Swing highs/lows are window extremes with ties counted.
- Lavender (`#b39ddb`) trendline `LH1→LH3` (or `HL1→HL3`) extended to
  `min(n+3, last+12)` bars.
- **BOS**: newest swing low after `LH1` that a later close broke
  (mirrored for up: swing high after `HL1` broken upward) — orange
  (`#ff9800`) dashed line from that swing to break+3 bars, label
  `BOS <price>`.
- **Supply zone**: body-top→high of the `LH3` candle (`HL3` mirrored:
  low→body-bottom demand zone), from that candle rightwards, red/green
  alpha 0.18, label `Supply`/`Demand` (`"autoZone": false` suppresses).
- **Trade** annotations: risk (red, alpha 0.15) / reward (green, alpha
  0.13) boxes and lines from `n-18` to `n+8`, bordered chips at the
  right end: `Entry X`, `SL X (N pips)`, `TP X (N pips)  1:R.R` with
  integer pips and one-decimal R (pip: FX 0.0001, JPY 0.01, XAU 0.1,
  indices 1).
- Layout/colours match the script: bg `#0d1117`, panel `#131a24`, grid
  `#222b38`, text `#c9d1d9`, up `#26a69a`, down `#ef5350`; price axis
  right hugging the plot, x-domain extended to `e+16` (`e = n+8`) so
  the chips fit, bold title top-left, subtitle
  `<TF> · times UTC · Hark analysis, not advice`, date ticks every
  18 bars (`DD Mon HH:MM` UTC), 5% price padding.
- `format: "json"` returns `detected.lower_highs` (or `higher_lows`),
  `detected.bos` and `detected.zone` as in the script (plus the classic
  `swings`/`trend`/`auto_zone` fields, and top-level `style` /
  `bars_shown`; `bars_used` stays the loaded count).

### Annotations

Every annotation is an object with a `type`. Colours accept names
(`"red"`, `"green"`, `"blue"`, `"orange"`, `"purple"`, `"yellow"`,
`"cyan"`, `"white"`, `"gray"`, …) or `"#RRGGBB"`. In classic style,
level labels (Entry/SL/TP/hline) are drawn as chips in a reserved axis
margin sized for the longest label plus the price numbers, stacked
vertically when they would collide — they are fully readable, never
clipped, and never drawn over the price-axis numbers. In hark style
they are bordered chips at the right end of the trade span (see above). In target
style trade labels are bold uppercase text right-aligned in the right
margin with full formatted prices (no boxes or shaded RR).
Prices are formatted symbol-aware (5 decimals for FX, 3 for JPY pairs,
2 for XAU/indices/crypto). The title sits top-left (classic also draws
the `BOS … - trend …` status on its own line underneath it).

| type | fields | notes |
|---|---|---|
| `trendline` | `points: [{time, price}, {time, price}]`, `extend` (bool), `color`, `label` | `points` also accepts `[[time, price], [time, price]]`, or `p1`/`p2`. `extend: true` projects the line to the right plot edge. |
| `hline` | `price`, `label`, `color`, `style` | `style`: `solid` \| `dashed` \| `dotted`. Label defaults to the formatted price. |
| `zone` | `fromPrice`, `toPrice`, `fromTime`/`toTime` (optional), `label`, `color`, `opacity` (0–1, default 0.18) | Shaded price band between the two prices. With no `fromTime` and `auto` on, the zone starts at the candle that formed the latest swing inside the band and extends right; otherwise times default to first/last bar (full width). |
| `marker` | `time`, `price`, `text` (e.g. `"LH"`, `"BOS"`), `color` | Diamond + label at the point. |
| `trade` | `side` (`buy`\|`sell`), `entry`, `stopLoss`, `takeProfit`, `time` (optional start), `label` | Classic: Entry/SL/TP lines start at `time` (or the last ~25% of the chart) and extend right, with the red risk / green reward boxes only over that span. Labels e.g. `Entry 1.07750`, `SL 1.07970 (22.0 pips)`, `TP 1.07310 (44.0 pips)  1:2.00R`. Hark: span is always `n-18..n+8` and labels use integer pips / `1:2.0R`. Aliases: `sl`, `tp`, `entryPrice`. |

Example:

```jsonc
"annotations": [
  {"type": "trendline", "points": [{"time": 1735761600, "price": 1.0989},
                                    {"time": 1736121600, "price": 1.0750}],
   "extend": true, "color": "#a78bfa", "label": "Resistance"},
  {"type": "hline", "price": 1.0650, "label": "Demand", "color": "#f59e0b", "style": "dashed"},
  {"type": "zone", "fromPrice": 1.0920, "toPrice": 1.0890,
   "fromTime": 1735851600, "toTime": 1735923600, "label": "Supply", "opacity": 0.16},
  {"type": "marker", "time": 1736013600, "price": 1.0839, "text": "LH"},
  {"type": "trade", "side": "sell", "entry": 1.0745, "stopLoss": 1.0805, "takeProfit": 1.0625}
]
```

### `auto: true`

In hark style the structure overlay (LH/HL tags, trendline, BOS, zone)
is drawn as described in the hark section above. In classic style,
`auto: true` detects market structure from the bars and draws it (and
returns it):

- **Fractal swings** — swing highs/lows with a configurable lookback
  (bars each side; default 5 on H1, 3 on other timeframes;
  `{"lookback": 5}` or top-level `"lookback"`), labelled
  `HH`/`HL`/`LH`/`LL` (equal extremes: `EQH`/`EQL`). Tags drawn follow
  `"swingLabels"`: `"key"` (default) labels only the last 3 lower highs
  (downtrend) / higher lows (uptrend) plus the swing broken by the BOS
  (at most 4); `"all"` labels every swing; `"none"` labels none. The
  returned JSON always lists every detected swing.
- **BOS** — the latest break of structure: a close through the most
  recent confirmed swing high (up) or swing low (down), drawn as a
  dashed orange segment from the broken swing to the break bar (not
  full width), labelled `BOS` at the break.
- **Trendline** — through the last 2–3 lower highs (downtrend) or
  higher lows (uptrend), extended only a few bars past the last point
  and labelled `Trend` at its end inside the plot.
- **Auto zone** (`"autoZone": true`, default) — supply zone in a
  downtrend (body-to-high of the last lower-high candle) or demand zone
  in an uptrend (body-to-low of the last higher-low candle), starting at
  that candle and extending right. Returned as `detected.auto_zone`.

### Responses

- `format: "png"` (default) → `200 image/png`, dark theme, green/red
  candles, price axis right (or `"priceAxis": "left"`), UTC time axis.
  Optional `"width"`/`"height"` (default 1540×825 target, 1200×800
  classic, 1320×770 hark, clamped 400×2400 / 300×1600).
- `format: "json"` → `200` JSON, same chart as base64 plus the detected
  structure (`style`, `bars_used`, `bars_shown`; in hark style
  `detected` also carries `lower_highs`/`higher_lows` and `zone`; target
  returns all bars shown and the classic detection fields):

```json
{
  "ok": true,
  "symbol": "GBPUSD",
  "timeframe": "H1",
  "style": "hark",
  "bars_used": 150,
  "bars_shown": 110,
  "detected": {
    "lower_highs": [{"time": 1735887600, "price": 1.2764, "kind": "high", "label": "LH1"}],
    "zone": {"kind": "supply", "from_price": 1.2602, "to_price": 1.2606,
             "time": 1736121600, "swing_time": 1736121600, "swing_price": 1.2606},
    "swings": [{"time": 1735761600, "price": 1.2844, "kind": "high", "label": "HH"}],
    "bos": {"direction": "down", "time": 1736172000, "price": 1.2496,
            "swing_time": 1736067600, "swing_price": 1.2496},
    "auto_zone": {"kind": "supply", "from_price": 1.2602, "to_price": 1.2606,
                  "time": 1736121600, "swing_time": 1736121600, "swing_price": 1.2606},
    "trend": {"direction": "down",
              "points": [{"time": 1735887600, "price": 1.2764},
                         {"time": 1736121600, "price": 1.2606}]}
  },
  "image_base64": "iVBORw0KGgo…"
}
```

### Errors (400 unless noted)

`{ "ok": false, "error": "<code>", "code": "<code>", "message": "…" }`

| code | when |
|---|---|
| `missing_api_key` / `invalid_api_key` (401) | no/invalid JFX API key |
| `insufficient_scope` (403) | key lacks `trades:read` |
| `rate_limited` (429) | per-key rate limit hit (`Retry-After: 60`) |
| `invalid_json` | body is not valid JSON |
| `invalid_spec` | missing symbol, bad annotation, bad `style`, `stopLoss == entry`, equal trendline times, … |
| `invalid_timeframe` | unknown timeframe |
| `invalid_format` | `format` is neither `png` nor `json` |
| `empty_bars` | no bars (inline empty, or none returned live) |
| `too_many_bars` | more than 1000 inline bars |
| `too_many_annotations` | more than 100 annotations |
| `non_finite_number` | a price/time is missing, non-numeric or non-finite |
| `symbol_not_found` | live symbol not on the connected account (with `suggestions`) |
| `ctrader_not_connected` (400) | no cTrader grant for the key's user (live bars only) |

## `GET /api/charts/render` (quick auto chart)

No body, no annotations — always loads live candles:

```bash
curl -sS -H "X-API-Key: $JFX_KEY" \
  "https://www.jfxjournal.site/api/charts/render?symbol=GBPUSD&timeframe=H1&count=120&auto=true" \
  -o chart.png
```

Query params: `symbol` (required), `timeframe=H1`, `count=120`,
`style=target|hark|classic` (default `target`; invalid → `400 invalid_spec`),
`method=price_action|smc|smc_lite` (absent = `smc` for target, legacy
`smc_lite` for hark/classic; invalid →
`400 invalid_spec`), `legend=true|false` (default `false`; invalid →
`400 invalid_spec`), `auto=true` (default on GET; `auto=false` disables),
`lookback`, `swingLabels=key|all|none`, `autoZone=true|false`,
`format=png|json`, `title`, `width`, `height`, `isDemo`, `accountId`,
`symbolId`, `from`/`to` (epoch).

## Explained analysis (`"method"`)

Accepted values: `"price_action"`, `"smc"`, and `"smc_lite"`. An absent
method defaults to `"smc"` for the `target` style and legacy `"smc_lite"`
for `hark`/`classic` (the old behaviour). The response JSON (`"format": "json"`) gains
top-level `"method"` and `"analysis"`. By default the PNG shows **no text
under the plot and no numbered markers** — the plot uses the full image
height (as in the legacy layout); the full reasons live in the JSON
`analysis` (and CLI `--explain`), where agents read them. Set
`"legend": true` to opt back into the old rendering: a numbered badge
(disc with the object id) on every analysed object plus a legend panel
under the plot (`id → short reason`, ≤ 90 chars; the full reason still
stays in JSON). The flag defaults to `false`, is accepted on POST bodies
and as the `legend` GET query param (`legend=true|false`; invalid →
`400 invalid_spec`), and never changes the JSON `analysis`. The CLI
mirrors this with `--explain out.json` (writes the analysis object) and
`--scale <factor>` (fixture-loader price scaling only). Analysis only —
it never places orders.

```json
{
  "method": "smc",
  "bias": "buy",
  "bias_reason": "BOS up: bar 14 Dec 05:00 closed 161.575 through high swing 161.503 (14 Dec 01:00) - …",
  "objects": [
    { "id": 1, "kind": "bos", "prices": [161.503], "bar_times": [1797200400, 1797224400],
      "reason": "BOS: close 161.575 (14 Dec 05:00) broke the high swing 161.503 (14 Dec 01:00) - …",
      "short_reason": "BOS: close 161.575 (14 Dec 05:00) broke the high swing 161.503…" }
  ],
  "trade": { "side": "buy", "entry": 161.405, "stop_loss": 161.332, "take_profit": 161.953,
              "rr": 7.51, "entry_reason": "…", "sl_reason": "…", "tp_reason": "…" },
  "invalidation": "Buy bias invalidated by a close beyond the OB far edge 161.352 …"
}
```

Every `reason` cites the actual bars (UTC `DD Mon HH:MM` + price) behind
the object — no generic text. `"trade"` is `null` (with a top-level
`"no_trade_reason"`) when no setup passes every rule; `trade: null` is a
valid, fully-reasoned result.

- **`price_action`** — fractal swings (lookback from `"lookback"` /
  `auto.lookback`, default 3 in hark style). Trend from HH/HL (up),
  LH/LL (down), else range — the proving swings are cited in
  `bias_reason` (a broken opposite tail that resumes the trend is also
  cited). Trendline only through ≥ 2 trend-side swings, flagged
  `unconfirmed` unless a third touch lies on the line, with later
  violations counted. Support/resistance are swing clusters with ≥ 2
  reactions (all reactions cited). Entry trigger is the most recent pin
  bar / engulfing / inside-bar break at a level or the trendline (last 30
  bars). Trades are with-trend only: SL beyond the invalidating swing,
  TP at the next opposite level, minimum 1:1.5 RR.
- **`smc`** — BOS (continuation break) vs CHoCH (first break against the
  prior trend), each citing the broken swing and the closing bar. The
  order block is the **last opposite-colour candle before the impulsive
  leg** that caused the break; its zone is body→wick, and it is valid
  only if the leg left a matching FVG and no later close mitigated it
  (nearer rejected candidates are named in the reason). FVGs are
  3-candle gaps (unfilled ones shown). Liquidity is an equal-highs/lows
  pair (≤ 2 pips) or a swept swing. The dealing range is the leg's
  origin swing to the break-bar extreme: buys only from discount
  (< 50%), sells only from premium (> 50%). Trade: entry at the OB near
  edge, SL beyond the OB far edge (+2 pips), TP at the nearest unbroken
  opposite swing, minimum 1:2 RR.
- **`smc_lite`** (legacy default for hark/classic) — explains the legacy hark overlays
  (trendline, BOS, supply/demand zone) with bar-citing reasons and never
  proposes a trade; rendering is unchanged from before this field existed.

## Offline CLI (`jfx-chart`)

Same renderer, no server — for agent harnesses working offline:

```bash
cargo build -p jfx_chart --bin jfx-chart   # in rust/
jfx-chart --spec spec.json --bars bars.json --out chart.png
```

`--bars` may be a bare bar array or a `/api/ctrader/candles` response
object with a `bars` array: `{ "symbol": "EURUSD", "bars": [ … ] }`.
Bars may also live in the spec's own `"bars"` field. The detected
structure (`auto`) and the explained analysis are printed as JSON to
stdout. `--explain out.json` additionally writes the bare analysis object
to a file; `--scale <factor>` multiplies loaded OHLC prices (fixture
loader only, e.g. `--scale 0.01` for the captured USDJPY fixture whose
candles came back 100× too large — see `migration/CHARTS-REPORT.md`).
Specs mirror the POST body above (`symbol`, `timeframe`, `title`,
`style`, `method`, `legend`, `auto`, `swingLabels`, `autoZone`,
`annotations`, `width`, `height`).
