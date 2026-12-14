# JFX Journal — where is it slow? (MEASURE ONLY)

- **Date (UTC):** 2026-12-14 01:31–01:37Z · **Branch:** `rust-migration`
- **Scope:** no source/config/workflow/secret changes; no write/trade endpoints called;
  no cTrader live accounts. Only this file was created.
- **Discrepancy vs task wording:** the task calls `https://jfx8.vercel.app` the
  "(TS backend)", but on this branch `vercel.json` rewrites every `/api/*` onto the
  single Rust function `api/rs.rs` (`__p=` param), and `api/rs.rs:26-30` states the
  old TS entry files were deleted. All measurements below are of what production
  actually served; code reading covers both `api/_lib/*` (TS reference) and `rust/`.

## Method

- `curl -w "%{http_code} %{time_starttransfer} %{time_total} %{size_download}"`,
  **5 runs per URL**, unauthenticated. Median = 3rd of sorted values;
  **p90 = nearest-rank (5th of 5 = max)** — with n=5 the p90 *is* the worst run.
- "Cold" = run 1 (first request in the burst; `x-vercel-cache: MISS` confirms it
  was not edge-cached). "Warm" = runs 2–5. This is not a guaranteed-idle cold
  start, but the run-1 penalty is consistently ~500 ms on function routes.
- Authenticated latency for Finnhub/FMP could **not** be measured (no token was
  used, per constraints); those endpoints returned 401 before any upstream call.
- Production asset hashes: `index-OlKrZEmP.js`, `vendor-react-KvC4rN0d.js`,
  `vendor-ui-DjNoCyaM.js`, `vendor-supabase-BiHzSKx7.js`, `index-DzXAplXY.css`
  (from the live `/` HTML). Build section below is a local `npm ci && npx vite build`.

## 1. Production measurements (`https://jfx8.vercel.app`)

| URL | Status | Size (B) | TTFB median ms | TTFB p90 ms | Total median ms | Total p90 ms | Cold run-1 total ms | Cache |
|---|---|---|---|---|---|---|---|---|
| `/` (HTML) | 200 | 2,688 | 167 | 346 | 167 | 346 | 346 | MISS → HIT (`no-cache, no-store`) |
| `/assets/index-OlKrZEmP.js` | 200 | 334,024 | 22 | 37 | 25 | 40 | 25 | HIT (`public, max-age=0, must-revalidate`) |
| `/assets/vendor-react-KvC4rN0d.js` | 200 | 145,795 | 20 | 31 | 22 | 33 | 33 | HIT (same) |
| `/assets/vendor-ui-DjNoCyaM.js` | 200 | 287,898 | 23 | 23 | 25 | 30 | 26 | HIT (same) |
| `/assets/vendor-supabase-BiHzSKx7.js` | 200 | 193,823 | 18 | 21 | 20 | 24 | 24 | HIT (same) |
| `/assets/index-DzXAplXY.css` | 200 | 238,072 | 19 | 177 | 22 | 179 | 179 | MISS → HIT (same) |
| `/api/economic-calendar` | 200 | 23,586 | 114 | 785 | 117 | 785 | 785 | MISS every run (`public, max-age=0, must-revalidate`) |
| `/api/candles?symbol=EURUSD&timeframe=H1` | 200 | 159,277 | 21 | 1,780 | 23 | 1,895 | 1,895 | MISS → HIT (`public, max-age=60`) |
| `/api/finnhub/market-news` | **401** | 40 | 112 | 578 | 112 | 578 | 578 | MISS (`max-age=0`) |
| `/api/fmp/quote?symbol=AAPL` | **401** | 40 | 101 | 621 | 101 | 621 | 621 | MISS (`max-age=0`) |
| `/api/ctrader/accounts` | **401** | 40 | 144 | 681 | 144 | 681 | 681 | MISS (`max-age=0`) |
| Google Fonts CSS #1 (Inter + JetBrains Mono) | 200 | 2,085 | ~111 | ~113 | ~111 | ~113 | 108 | third-party, render-blocking |
| Google Fonts CSS #2 (Material Symbols) | 200 | 2,598 | ~108 | ~112 | ~108 | ~112 | 109 | third-party, render-blocking |

401 body (all three APIs): `{"error":"Missing Authorization header"}` — auth is
rejected before any upstream fetch, so warm ~100–144 ms is pure function overhead.

Wire sizes with `curl --compressed` (gzip): index.js 101,035 B,
vendor-react 48,749 B, vendor-ui 84,539 B, vendor-supabase 51,998 B, CSS 33,155 B.

**Region (`x-vercel-id`):** static assets `sfo1::…` (edge SFO, San Francisco);
function routes `sfo1::iad1::…` — edge SFO forwarding to function region
**iad1 (Washington, D.C.)**, identical on every run. So the browser/CDN edge and
the executing function are on opposite US coasts.

**Reading the table:** from this (US-West) runner, CDN-HIT assets are 20–40 ms —
the network is *not* the problem here. The costs are (a) the ~500–670 ms cold
penalty on every function MISS (run 1: econ 785 ms, 401s 578–681 ms, candles
1,780 ms TTFB), (b) candles' cold MISS (1,895 ms total, 156 KB JSON), after which
the 60 s edge cache makes it ~20 ms, and (c) asset/API cache headers:
hashed `/assets/*` are served `max-age=0, must-revalidate`, forcing a browser
revalidation round-trip on every load despite immutable filenames, and the
401/econ APIs are MISS on every run (`max-age=0`).

## 2. Build — `npm ci && npx vite build`

Succeeded (9,633 modules transformed, built in ~16 s). 10 largest output chunks
(Vite-reported sizes; kB = decimal):

| # | Chunk | Raw kB | Gzip kB | On first load? |
|---|---|---|---|---|
| 1 | `vendor-tiptap-*.js` | 479.93 | 150.36 | No (lazy: Notes/editor) |
| 2 | `vendor-charts-*.js` | 427.90 | 122.45 | No (lazy: charts/recharts) |
| 3 | `index-*.js` (entry) | 333.80 | 99.07 | **Yes** |
| 4 | `vendor-ui-*.js` | 287.90 | 81.91 | **Yes (modulepreload)** |
| 5 | `AIChat-*.js` | 267.98 | 77.82 | No (lazy) |
| 6 | `index-*.css` | 237.93 | 34.40 | **Yes** |
| 7 | `vendor-openui-*.js` | 205.49 | 64.30 | No (lazy) |
| 8 | `vendor-posthog-*.js` | 198.89 | 66.24 | No (deferred init) |
| 9 | `vendor-supabase-*.js` | 193.82 | 50.95 | **Yes (modulepreload)** |
| 10 | `Analytics-*.js` | 178.70 | 45.53 | No (lazy) |
| — | `vendor-react-*.js` | 145.80 | 47.23 | **Yes (modulepreload)** |

**First load** (exactly the `<script>` + `modulepreload` + stylesheet refs in
`dist/index.html`, matching the live HTML): JS = index + vendor-react +
vendor-ui + vendor-supabase = **961.3 kB raw / 279.2 kB gzip**; CSS 237.9 kB raw /
34.4 kB gzip; **total 1,199.2 kB raw / 313.6 kB gzip** before any data, fonts, or
lazy chunk. `vendor-ui` is preloaded because `vite.config.mjs:1514-1533`
(`manualChunks`) pins clsx/tailwind-merge/@dnd-kit/motion/lucide-react/
@tabler/icons-react into it and the entry graph touches it — so those UI deps
ride on first paint even where the screen doesn't need them yet. Total dist
assets: 57 files, 4,124,379 B raw.

## 3. Candle freshness — EURUSD H1 is 37.7 days stale

`GET /api/candles?symbol=EURUSD&timeframe=H1` returned 2,000 bars with
`last_bar_time = 1793944800` = **2026-11-06 06:00 UTC**, `updated_at =
2026-11-06T07:37:33Z`, `"stale": true`, `age_hours = 905.9` (≈37.7 days before
the 2026-12-14 measurement). First bar 2026-07-13. The response is served from
the shared Supabase `candle_series` store (`rust/.../handlers/candles.rs:41-88`,
`fetch_candle_series` in `reqwest_upstream.rs:173-179`), **not** live cTrader.
(The harvest endpoint itself was deliberately **not** called — code-read only.)

Why the daily harvest (`vercel.json` cron `0 3 * * *` → `/api/candles/harvest`)
could be failing, in order of certainty:

1. **Proven in code — the Rust tick is a stub.** Production `api/rs.rs:175-188`
   builds `ReqwestUpstream`, whose `harvest_tick()` *unconditionally* returns
   `Err("harvest broker session is Phase 2b (not wired in this build)")`
   (`rust/crates/jfx_api/src/reqwest_upstream.rs:278-283`); the handler maps
   that to HTTP 500 (`handlers/candles.rs:177-201`). The TS
   `api/candles/harvest.ts` that used to do this work no longer exists on this
   branch (`api/rs.rs:28-30`). So on this build the cron can never write a bar.
2. **Fail-closed auth before the tick.** `harvest_authorized`
   (`handlers/candles.rs:153-172`) returns false if both `CRON_SECRET` and
   `HARVEST_SECRET` are unset, or the presented secret doesn't match → 401;
   then a missing Supabase service key → 503 (`candles.rs:181-183`). Either
   misconfiguration silently stops harvesting (cron failures are invisible to
   users until charts go stale).
3. **Single-use token chain (risk if/when wired).** The service-account
   harvester (`rust/.../ctrader_harvester.rs:113-164`, mirroring
   `api/_lib/ctraderHarvester.ts:110-151`) must mint from
   `service_config.ctrader_service_refresh_token` (env is bootstrap-only) and
   persist the rotated token; the Rust version persists best-effort
   (`let _ = service_config_set(...)`, `ctrader_harvester.rs:140-145`), so a
   failed persist burns the single-use grant and the *next* run fails with
   `ACCESS_DENIED`. It also hard-requires `CTRADER_SERVICE_ACCOUNT_ID ≠ 0`,
   a refresh token, and `CTRADER_CLIENT_ID/SECRET` (`ctrader_harvester.rs:118-139`).
4. **Schedule vs staleness definition (design flaw, even if fixed).**
   `stale` is computed as age > 2×timeframe *or* > 24 h (`candles.rs:126-128`):
   for H1 that's **2 hours**, but the cron runs **once daily** — a perfectly
   working harvest still leaves H1 flagged stale ~21 h/day, and the
   `max-age=60` edge cache plus daily cadence cannot make `updated_at` fresh.
5. **Timeout risk (inferred).** The function is capped at `maxDuration: 60`
   (`vercel.json`); harvesting every symbol × timeframe over one WS session
   (`ctraderHarvester.ts:156-183` pattern) is a bounded-tick design, and an
   overrun would kill the run mid-batch (and, per #3, possibly burn the grant).

## 4. Startup — what runs before the first screen

Code path: `index.tsx:10-15` renders `<App/>` immediately (no WASM wait, see
below). `App.tsx:1342-1344`: while `isInitialLoading`, the *only* thing rendered
is `<BrandedLoader/>` — no dashboard, no auth form.

1. **WASM init wait: zero — WASM is not in the app at all.**
   `rust/wasm/jfxStats.ts:6` states "Nothing in the app imports this file yet";
   `rust/crates/jfx_stats/pkg/` does not exist in tree, and no app file imports
   `jfxStats`/`initJfxStats` (grep-verified). `initJfxStats()` (`jfxStats.ts:174-180`,
   async `wasm.default(input)`) is never called. Stats on the dashboard are the
   TS implementations. (So a hypothetical WASM-init block does not exist today;
   wiring it in front of first paint would *add* one.)
2. **Supabase session — network `getUser()`, then profile, sequentially.**
   `hooks/useAuth.ts:91-108` (`initApp`): `await withTimeout(authService.getCurrentUser(), 8000)`
   → `supabase.auth.getUser()` (`services/authService.ts:47-50`, a network
   validation call, not the local `getSession()`), **then**
   `await withTimeout(loadUserData(userId), 8000)` → `profiles` `select('*')`
   `.single()` (`authService.ts:52-59`). Only in `finally` is
   `isInitialLoading` cleared. So ≥2 sequential Supabase round-trips gate the
   loader; worst case ≈16 s (two 8 s timeouts back-to-back) before even the
   Auth screen appears. `onAuthStateChange` (`useAuth.ts:113-118`) can also
   re-run `loadUserData`, i.e. a duplicate profile fetch racing the first.
3. **Data fetches — after auth, themselves sequential in part.**
   `useData` fires on `[userId, userProfile]` (`hooks/useData.ts:168-186` — a
   profile-object change re-triggers it). `loadInitialData` (`useData.ts:86-164`):
   `Promise.all([getTrades, getNotes, getDailyBias])`, **then** sequential
   `getCashTransactions` (lines 100-105), then conditional `getEASession`
   (134-139). `isDataLoading` does not blank the shell (Dashboard gets
   `isLoading={isDataLoading}`), so the frame can appear empty/spinning until
   the slowest of these resolves. Realtime channels for
   trades/notes/daily_bias/cash_transactions (+ea_sessions) subscribe in
   parallel (`useData.ts:219-342`) — setup traffic competing with first data.
4. **Non-blocking/parallel:** `usePortfolios` paints from the localStorage
   cache first (`hooks/usePortfolios.ts:133-136, 258-265`) and syncs in the
   background; PostHog `initAnalytics()` is deferred (`App.tsx:126-129`).
5. **First-visit splash:** `App.tsx:1426-1433` returns `<BetaSplash/>` instead
   of the dashboard until dismissed (persisted in `jfx_beta_seen_v1`) — an
   extra user-tap step on first load, gated *after* auth/data above.

**Estimate (steps, not browser-timed):** 1 HTML fetch + 4 JS + 1 CSS (parallel,
but 313.6 kB gzip to parse) → 2 sequential auth RTTs → 3 parallel data RTTs →
1 sequential cash-txn RTT (+1 ea_session) before the dashboard is fully real.
At an assumed 80–200 ms per Supabase RTT that is roughly **0.5–1.4 s of
post-JS waiting**, on top of JS download/parse; the 8 s timeouts bound the
pathological case at ~16 s of loader.

## 5. Supabase queries on Dashboard/Journal load

Journal and Dashboard add **no** extra trades query of their own — both render
from the in-memory arrays `useData` loaded once at startup (e.g.
`components/Journal.tsx` filters `trades` in JS). Everything below runs on
every app load for a signed-in user:

| Query (in load order) | Code | Shape | Paginated? |
|---|---|---|---|
| `auth.getUser()` | `services/authService.ts:47-50` | network session validation | n/a |
| `profiles` select `*` eq id, `.single()` | `services/authService.ts:52-59` | 1 row | single |
| `portfolios` select `*` eq user, order by `created_at` | `services/dataService.ts:279-287` (`fetchPortfolios`, via `usePortfolios` sync) | all portfolios (+ possible insert/backfill writes on first sync, `usePortfolios.ts:174-235`) | **No limit** |
| `trades` select ~40 cols eq user, `deleted_at is null`, order `date desc` | `services/dataService.ts:1209-1288` (`getTrades`, cols at `:59-75`) | **all trades, every load**; mapped row-by-row in JS (`:1271-1276`) | **No `limit`/`range` — fetch-all** |
| `notes` select `*` eq user, order `created_at desc` | `services/dataService.ts:1743-1752` | all notes | **No** |
| `daily_bias` select `*` eq user | `services/dataService.ts:1933-1944` | all bias rows | **No** |
| `cash_transactions` select `*` eq user, order `date desc` | `services/dataService.ts:2258-2292` | all rows; runs **after** the Promise.all above; may flush offline writes (`:2285`) | **No** |
| `ea_sessions` select `*` eq `sync_key`, `.maybeSingle()` | `services/dataService.ts:2107-2116` | conditional (EA users only) | single |

Within `getTrades` there is also a schema-drift retry loop: up to **50**
sequential retries stripping one named missing column per attempt
(`dataService.ts:1219-1234`), plus a full fallback re-query without
`portfolio_id` (`:1247-1252`) — correct behaviour, but a worst case of dozens
of round-trips before History renders. Downstream, App derives
`portfolioTrades`/`tradeCounts`/`totalPnL` by filtering/reducing the full
array on every render (`App.tsx:241-256, 1435`), so cost grows linearly with
lifetime trade count and is paid on every load, in every view.

## Top 5 slowdowns (ranked by user-felt impact)

1. **Auth-gated loader:** nothing renders until `getUser()` (network) *and* the
   profile query both finish sequentially (`useAuth.ts:91-108`, loader at
   `App.tsx:1342`) — a BrandedLoader on every visit, up to ~16 s worst case.
   *Fix: paint the shell from the local session (`getSession()`) and load the profile non-blocking.*
2. **First-load JS weight:** 961.3 kB raw / 279.2 kB gzip JS (+237.9 kB CSS) is
   preloaded before first paint, including the 287.9 kB `vendor-ui` bundle the
   entry graph drags in (`vite.config.mjs:1514-1533`); phone parse/download
   dominates startup (§2).
   *Fix: lazy-split `vendor-ui` (drop its `modulepreload` from first paint) and code-split the static entry imports in `App.tsx`.*
3. **Candles 37.7 days stale:** the Rust harvest tick is an unwired stub
   returning 500 (`reqwest_upstream.rs:278-283`), so Backtest/charts serve
   November data indefinitely (§3).
   *Fix: wire `harvest_tick` to the existing `ctrader_harvester` service session (persisting the rotated token) and run it more often than daily for H1.*
4. **Fetch-all Supabase load:** every startup downloads *all* trades/notes/
   daily_bias/cash_transactions unpaginated (cash txn sequentially last), then
   re-derives portfolio stats over the full array (§5) — cost grows with the
   user's lifetime history.
   *Fix: paginate trades (recent window + lazy History paging) and fetch cash transactions in the initial `Promise.all`.*
5. **Cold/MISS penalty everywhere:** function routes pay ~500–670 ms cold
   (p90s in §1), `/assets/*` hashed files are `max-age=0` (revalidation every
   load), econ/401 APIs are MISS-every-time, and the function runs in iad1
   while the edge serves from sfo1.
   *Fix: set `immutable` long-cache for `/assets/*`, sane SWR cache for the calendar, and pin the function region to the edge region serving users.*
