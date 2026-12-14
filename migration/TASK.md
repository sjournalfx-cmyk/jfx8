# Task: MEASURE ONLY — where is JFX Journal slow?

Branch: `rust-migration`. Do NOT change any source code, config, `vercel.json`, workflows, or secrets. Only create `migration/PERF-REPORT.md`. Do not call any write/trade endpoint. No cTrader live accounts.

## Measure (use curl -w timings, 5 runs each, report median + p90 ms, status code)
1. Production `https://jfx8.vercel.app` (TS backend, public):
   - `/` HTML (TTFB, total) and each JS/CSS asset it loads (size + time).
   - API: `/api/economic-calendar`, `/api/candles?symbol=EURUSD&timeframe=H1`, `/api/finnhub/market-news`, `/api/fmp/quote?symbol=AAPL`, `/api/ctrader/accounts` (expect 401, just time it). Note cold (1st) vs warm.
   - Which Vercel region served it (`x-vercel-id` header).
2. Build: `npm ci && npx vite build`; list the 10 largest output chunks (raw + gzip KB) and total JS shipped on first load.
3. Candle freshness: newest candle timestamp returned by `/api/candles` for EURUSD H1, vs now. Read `api/` + `rust/` harvest code and say why the daily harvest could be failing (do not fix).
4. Startup: from the code, list what runs before the first screen shows (WASM init wait, Supabase session, data fetches) and estimate the blocking steps.
5. Supabase: from the code, list the queries run on Dashboard/Journal load and whether they are paginated or fetch all trades.

## Report (`migration/PERF-REPORT.md`)
A table of measurements, then the top 5 slowdowns ranked by user-felt impact, each with a one-line suggested fix (do not implement).
