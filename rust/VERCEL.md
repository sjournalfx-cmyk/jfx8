# Rust API on Vercel (preview only, branch `rust-migration`)

The Axum port in `crates/jfx_api` now also runs as a Vercel Serverless
Function on preview deployments of this branch. Production (`main`)
is untouched: this wiring exists only on `rust-migration`, and pushes
to it create Vercel **preview** deployments only.

## How it is wired

```
browser ──► /api/ctrader/accounts?x=1
              ──vercel.json rewrite──► /api/rs?__p=/api/ctrader/accounts&x=1
                                         │ api/rs.rs (single-segment function)
                                         ▼ (rebuild URI from __p, drop helper param)
                                   jfx_api::app router ──► /api/ctrader/accounts handler
```

* `api/rs.rs` — one single-segment Rust function (route `/api/rs`).
  It builds the existing `jfx_api::app(...)` router from
  `Config::from_env()` and serves it through `vercel_runtime`'s Axum
  `VercelLayer` (`run(app)`). No business logic is duplicated; no port
  is bound; no background loops run.
* Why single-segment + `__p`: the previous entrypoint,
  `api/rs/[...path].rs`, only matched **one** path segment after
  `/api/rs/` on `vercel_runtime` 2.4 — `/api/rs/health` and
  `/api/economic-calendar` → `/api/rs/economic-calendar` worked, but
  every multi-segment route (`/api/ctrader/accounts`,
  `/api/finnhub/market-news`, `/api/fmp/quote`, even direct
  `/api/rs/finnhub/market-news`) returned a **platform** 404 and the
  function was never invoked (seen live on production, 2026-12-10,
  then rolled back). Rewrites therefore target the bare `/api/rs`
  destination and carry the original path in `?__p=…`; `api/rs.rs`
  rebuilds the request URI from it (original query string kept,
  helper param dropped) before handing off to `jfx_api::app`.
* Root `Cargo.toml` — thin bridge package (`jfx-vercel-api`). The
  official Vercel Rust builder finds the manifest by walking up from
  the entrypoint and builds the `[[bin]]` whose `path` is
  `api/rs.rs`. It depends on `jfx_api` by path
  (`rust/crates/jfx_api`); the `rust/` workspace and its `Cargo.lock`
  are unchanged. Root `Cargo.lock` pins the bridge build.
* Runtime crate: official `vercel_runtime` **2.4** (`axum` feature).
  The legacy community runtime (`vercel-rust@4.0.9` /
  `vercel_runtime` 1.x) is archived/deprecated upstream, so there is
  deliberately **no** legacy `"runtime"` string in `vercel.json`; the
  official builder auto-detects `.rs` functions. The `functions`
  entry for `api/rs.rs` only sets `maxDuration: 60`
  (harvest ticks and broker calls are bounded well under that).
* Release profile at the root is trimmed for builder limits
  (`lto = "thin"`, `codegen-units = 16`, `strip = "symbols"`;
  the `rust/` workspace keeps its fat-LTO profile for the VPS binary).
  Local cold release build ≈ 2 min, binary ≈ 9 MB.
  `vercel_runtime` 2.4 needs Rust ≥ 1.85 (edition 2024); the Vercel
  builder installs a current stable toolchain. The `rust/` workspace
  still builds on its declared MSRV 1.74.
* `.vercelignore` excludes `target/` and `rust/target/`.

URI handling: `vercel.json` rewrites are, in order:

1. `/api/ctrader/candles` → `/api/rs?__p=/api/ctrader/trade&action=candles`
   (keeps the legacy `trade?action=candles` dispatch; the incoming
   query string merges after the destination query).
2. `/api` → `/api/rs?__p=/api` (bare root; the generic rule below
   also covers it, this is just belt-and-braces).
3. `/api/:path*` → `/api/rs?__p=/api/:path*` — every other `/api/...`
   path, any depth, including the cron path `/api/candles/harvest`.

The entrypoint rebuilds the URI from `__p`: the value is
percent-decoded, must be an `/api` path (boundary-checked), a legacy
`/api/rs` prefix inside it is unmounted (`__p=/api/rs/health` →
`/api/health`, so direct `/api/rs/...` calls — which also match
rule 3 — keep working), all other query pairs are kept raw and in
order, and `__p` itself is dropped. Direct/local invocations of the
function without `__p` fall back to stripping a `/api/rs` mount
prefix from the request path; public paths pass through unchanged.
Unit tests for every shape (single segment, nested, with query,
bare `/api/finnhub`) live in `api/rs.rs` (`cargo test` at the root
runs them).

## Routes served by Rust on this branch

Reached via the `vercel.json` rewrites above (public paths unchanged
for the frontend; every `/api/...` path of any depth lands on the one
Rust function):

| Public path | Rust handler |
|---|---|
| `GET /api/candles` | `handlers::candles::get_candles` |
| `GET\|POST /api/candles/harvest` | per-request harvest tick (cron `0 3 * * *` unchanged) |
| `/api/ctrader/candles` | legacy semantics kept: → `trade?action=candles` → `agent_candles` |
| `/api/ctrader/exchange`, `/refresh`, `/accounts`, `/trade`, `/logout` | cTrader handlers (incl. SSE spot stream) |
| `GET /api/economic-calendar` | calendar proxy |
| `GET /api/finnhub/:route*`, `GET /api/fmp/:route*` | proxies (bare `/api/finnhub` / `/api/fmp` keep the TS `[[route]]` `Unknown … route: undefined` 404 after auth; multi-segment slugs keep the first segment, like TS `getSingle`) |
| `/api/ctrader/callback` | OAuth redirect → SPA root, or native deep link for `jfx-native*` state |
| `POST /api/nvidia`, `POST /api/transcribe` | AI/Whisper proxies |
| `GET /api/health` | `{"engine":"rust","version":"<jfx_api version>"}` probe (direct `/api/rs/health` also reaches it: rule 3 rewrites it to `__p=/api/rs/health`, which unmounts to `/api/health`) |

No routes remain on TypeScript. `/api/keys` does not exist as a public
route (API keys are an internal `_lib` concept used by authenticated
handlers).

## Serverless function count (Hobby limit: 12)

The Rust entrypoint is the **only** serverless function on this
branch: **1 total** (`api/rs.rs`). The twelve TS entry files the
rewrites replaced were deleted here — they live on in git history and
on `main` as the rollback copy:

`api/candles/index.ts`, `api/candles/harvest.ts`,
`api/ctrader/accounts.ts`, `api/ctrader/callback.ts`,
`api/ctrader/exchange.ts`, `api/ctrader/refresh.ts`,
`api/ctrader/trade.ts`, `api/economic-calendar.ts`,
`api/finnhub/[[route]].ts`, `api/fmp/[[route]].ts`, `api/nvidia.ts`,
`api/transcribe.ts`.

`api/_lib/*` is kept: the Vite dev middleware
(`vite.config.mjs` imports `harvesterNet.mjs` / `harvestCore.js`) and
several vitest files import it directly, and `_lib` files are not
counted as functions. Vite build, headers, and CSP in `vercel.json`
are unchanged. The Vercel cron `/api/candles/harvest` (`0 3 * * *`)
still resolves — via its rewrite — to the Rust function.

## Configuration

Environment only, same variable names as the TS API
(`SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `CTRADER_CLIENT_ID`,
`CRON_SECRET`, … — see `crates/jfx_api/src/config.rs`). Values are
read once per cold start; nothing is hardcoded or committed.

## Notes / risks

* Platform-side assumption to confirm on the first preview deploy of
  this wiring: for a rewrite destination containing a query string,
  Vercel substitutes `:path*` into the `__p` value and merges the
  incoming query string after the destination query (so
  `/api/candles?symbol=EURUSD` arrives as
  `/api/rs?__p=/api/candles&symbol=EURUSD`). The entrypoint is
  order-agnostic about where `__p` lands among the pairs and
  percent-decodes it, but if a preview shows query params missing on
  rewritten routes, this merge — not the Rust code — is the suspect.
* Candle harvest runs **per request** (`harvest_tick`), so the
  existing Vercel cron works unchanged; there is no in-process loop.
* In-memory state (calendar cache, local rate limiter, broker WS
  sessions) is per function instance, same caveat as any serverless
  deployment. Broker WS reader tasks live only for the invocation.
* SSE streaming relies on the runtime's response streaming
  (`text/event-stream`); the spots stream needs the 60 s
  `maxDuration` — if the plan rejects it at deploy time, lower it and
  re-check long-running harvest/transcribe calls.
* A preview deploy is the first real test of the builder path
  (root manifest discovery + path dependency). Local verification
  covered: release build of the exact `[[bin]]`, router unit tests,
  and HTTP smoke tests against the binary (health, 400/401/503/404
  shapes) under both URI forms. (The first previews of `64d348e`
  failed before building: 13 functions exceeded the Hobby limit of
  12 — fixed by deleting the replaced TS entries, above.)

## Roll back to TypeScript

1. Restore the deleted TS entry files from `main` (see list above),
   e.g. `git checkout main -- api/candles api/ctrader api/economic-calendar.ts api/finnhub api/fmp api/nvidia.ts api/transcribe.ts`.
2. Delete the three `/api/rs?__p=…` rewrite entries (and the
   `api/rs.rs` entry under `functions`) from `vercel.json`.
   The restored TS functions take over immediately.
3. Restore `test/ctraderProxyAllowlist.test.ts`'s import of
   `../api/ctrader/trade` (it now reads the Rust tables from
   `rust/crates/jfx_api/src/ctrader_pt.rs` / `ctrader.rs`).

Optionally also remove `api/rs.rs`, root `Cargo.toml`/`Cargo.lock`,
and `.vercelignore`. `api/_lib/*` is needed by the TS functions and
stays either way.
