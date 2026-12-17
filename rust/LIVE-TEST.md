# Live candle smoke test (Vercel preview, `rust-migration`)

Verify the wired Rust broker session (`ctrader_live`) against a **preview**
deployment of this branch. Production (`main`) is unaffected. Commands use
environment variables only — never paste a real key into a file or commit.

```bash
# Preview URL from the Vercel dashboard (Deployments → the rust-migration build).
export PREVIEW="https://<preview-deployment>.vercel.app"

# Create a key in the app (Settings → Developer Tools) with `trades:read`.
# Keep it in the shell environment; never commit it.
export JFX_API_KEY="jfx_pat_..."

# 0. Rust engine probe: {"engine":"rust","version":"…"}.
curl -sS "$PREVIEW/api/health"
```

## 1. `GET /api/ctrader/candles` (harvester/WS path)

```bash
# USDJPY H1. Expect ok:true, symbol "USDJPY", digits 3, unit "price",
# and bar prices in real units (close ~161.805, NOT 16180.5).
curl -sS \
  -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/ctrader/candles?symbol=USDJPY&timeframe=H1&count=5"

# Same response, compact assertions (jq required).
curl -sS \
  -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/ctrader/candles?symbol=USDJPY&timeframe=H1&count=5" \
  | jq '{ok, symbol, symbolId, timeframe, digits, unit, accountId, isDemo, count, close: .bars[-1].close, warnings}'

# EURUSD digits 5 (close ~1.07616) and XAUUSD digits 2 (close ~3720.05).
curl -sS -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/ctrader/candles?symbol=EURUSD&timeframe=H1&count=5" \
  | jq '{symbol, digits, close: .bars[-1].close}'
curl -sS -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/ctrader/candles?symbol=XAUUSD&timeframe=H1&count=5" \
  | jq '{symbol, digits, close: .bars[-1].close}'

# Resolution by broker id (use the symbolId returned above).
curl -sS -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/ctrader/candles?symbolId=1&timeframe=H1&count=5"
```

Expected shape (unchanged from the TypeScript handler):

```json
{
  "ok": true,
  "symbol": "USDJPY",
  "symbolId": 3,
  "timeframe": "H1",
  "digits": 3,
  "unit": "price",
  "accountId": 42,
  "isDemo": true,
  "count": 5,
  "bars": [{ "time": 1700000000, "open": 161.8, "high": 161.81, "low": 161.79, "close": 161.805 }],
  "warnings": []
}
```

An empty window returns `count: 0` with `warnings: ["no_bars_for_window"]`
(the handler retries once first, adding
`first_fetch_returned_no_bars_retried_ok` when the retry succeeds). Broker
errors return a JSON body `{ "error": "<broker message>" }` (HTTP 500), never
an empty/panicking response.

## 2. `POST|GET /api/charts/render` (live load, no inline `bars`)

```bash
# POST with no "bars": the renderer must load candles through the same path.
curl -sS -o /tmp/jfx-preview-chart.png -w "%{http_code} %{content_type}\n" \
  -H "X-API-Key: $JFX_API_KEY" \
  -H "Content-Type: application/json" \
  -X POST "$PREVIEW/api/charts/render" \
  -d '{"symbol":"USDJPY","timeframe":"H1","count":120,"auto":true,"format":"png"}'

# JSON variant: ok:true, bars_used > 0, detected present, image_base64 PNG.
curl -sS \
  -H "X-API-Key: $JFX_API_KEY" \
  -H "Content-Type: application/json" \
  -X POST "$PREVIEW/api/charts/render" \
  -d '{"symbol":"USDJPY","timeframe":"H1","count":120,"auto":true,"format":"json"}' \
  | jq '{ok, symbol, timeframe, bars_used, trend: .detected.trend.direction, png: (.image_base64 | startswith("iVBORw0KGgo"))}'

# GET quick chart (live candles always).
curl -sS -o /tmp/jfx-preview-get.png -w "%{http_code} %{content_type}\n" \
  -H "X-API-Key: $JFX_API_KEY" \
  "$PREVIEW/api/charts/render?symbol=USDJPY&timeframe=H1&count=120&auto=true"
```

## 3. Failure modes (no key values)

```bash
# No key -> 401 JSON; a demo account with no cTrader grant -> 400
# ctrader_not_connected; an unknown symbol -> 400 symbol_not_found.
curl -sS -i "$PREVIEW/api/ctrader/candles?symbol=EURUSD&timeframe=H1" | head -20
```

Record the exact HTTP status, `warnings`, and the last bar `close` from each
call; correlate failures with the preview function logs (Vercel → Deployment →
Functions) rather than guessing.
