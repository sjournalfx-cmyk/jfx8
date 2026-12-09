# Rust API on Vercel (preview only, branch `rust-migration`)

The Axum port in `crates/jfx_api` now also runs as a Vercel Serverless
Function on preview deployments of this branch. Production (`main`)
is untouched: this wiring exists only on `rust-migration`, and pushes
to it create Vercel **preview** deployments only.

## How it is wired

```
browser ──► /api/candles ──vercel.json rewrite──► /api/rs/candles
                                                    │ api/rs/[...path].rs
                                                    ▼ (strip "/api/rs", add "/api")
                                              jfx_api::app router ──► /api/candles handler
```

* `api/rs/[...path].rs` — one catch-all Rust function. It builds the
  existing `jfx_api::app(...)` router from `Config::from_env()` and
  serves it through `vercel_runtime`'s Axum `VercelLayer`
  (`run(app)`). No business logic is duplicated; no port is bound; no
  background loops run.
* Root `Cargo.toml` — thin bridge package (`jfx-vercel-api`). The
  official Vercel Rust builder finds the manifest by walking up from
  the entrypoint and builds the `[[bin]]` whose `path` is
  `api/rs/[...path].rs`. It depends on `jfx_api` by path
  (`rust/crates/jfx_api`); the `rust/` workspace and its `Cargo.lock`
  are unchanged. Root `Cargo.lock` pins the bridge build.
* Runtime crate: official `vercel_runtime` **2.4** (`axum` feature).
  The legacy community runtime (`vercel-rust@4.0.9` /
  `vercel_runtime` 1.x) is archived/deprecated upstream, so there is
  deliberately **no** legacy `"runtime"` string in `vercel.json`; the
  official builder auto-detects `.rs` functions. The `functions`
  entry for `api/rs/[...path].rs` only sets `maxDuration: 60`
  (harvest ticks and broker calls are bounded well under that).
* Release profile at the root is trimmed for builder limits
  (`lto = "thin"`, `codegen-units = 16`, `strip = "symbols"`;
  the `rust/` workspace keeps its fat-LTO profile for the VPS binary).
  Local cold release build ≈ 2 min, binary ≈ 9 MB.
  `vercel_runtime` 2.4 needs Rust ≥ 1.85 (edition 2024); the Vercel
  builder installs a current stable toolchain. The `rust/` workspace
  still builds on its declared MSRV 1.74.
* `.vercelignore` excludes `target/` and `rust/target/`.

URI handling: rewrites preserve the suffix
(`/api/ctrader/trade` → `/api/rs/ctrader/trade`), and the entrypoint
normalizes both shapes — a rewritten URI has `/api/rs` stripped and
re-mounted under `/api`; a URI that already carries the public path
passes through unchanged. Query strings are preserved.

## Routes served by Rust on this branch

Rewritten in `vercel.json` (public paths unchanged for the frontend):

| Public path | Rust handler |
|---|---|
| `GET /api/candles` | `handlers::candles::get_candles` |
| `GET\|POST /api/candles/harvest` | per-request harvest tick (cron `0 3 * * *` unchanged) |
| `/api/ctrader/candles` | legacy semantics kept: → `trade?action=candles` → `agent_candles` |
| `/api/ctrader/exchange`, `/refresh`, `/accounts`, `/trade`, `/logout` | cTrader handlers (incl. SSE spot stream) |
| `GET /api/economic-calendar` | calendar proxy |
| `GET /api/finnhub/:route`, `GET /api/fmp/:route` | single-segment proxies |
| `POST /api/nvidia`, `POST /api/transcribe` | AI/Whisper proxies |
| `GET /api/rs/health` | `{"engine":"rust","version":"<jfx_api version>"}` probe |

Deliberately **not** rewritten (TypeScript still serves them):

* `/api/ctrader/callback` — OAuth redirect handler; no Rust route.
* Bare `/api/finnhub` and `/api/fmp` (no slug) — Rust proxies are
  single-segment (`{route}`), matching every slug the app calls.
* `/api/keys` does not exist as a public route (API keys are an
  internal `_lib` concept used by authenticated handlers).

All TS files under `api/**` are untouched and remain the fallback.
Vite build, headers, and CSP in `vercel.json` are unchanged.

## Configuration

Environment only, same variable names as the TS API
(`SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `CTRADER_CLIENT_ID`,
`CRON_SECRET`, … — see `crates/jfx_api/src/config.rs`). Values are
read once per cold start; nothing is hardcoded or committed.

## Notes / risks

* Candle harvest runs **per request** (`harvest_tick`), so the
  existing Vercel cron works unchanged; there is no in-process loop.
* In-memory state (calendar cache, local rate limiter, broker WS
  sessions) is per function instance, same caveat as any serverless
  deployment. Broker WS reader tasks live only for the invocation.
* SSE streaming relies on the runtime's response streaming
  (`text/event-stream`); the spots stream needs the 60 s
  `maxDuration` — if the plan rejects it at deploy time, lower it and
  re-check long-running harvest/transcribe calls.
* First preview deploy is the first real test of the builder path
  (root manifest discovery + path dependency). Local verification
  covered: release build of the exact `[[bin]]`, router unit tests,
  and HTTP smoke tests against the binary (health, 400/401/503/404
  shapes) under both URI forms.

## Roll back to TypeScript

Delete the `/api/rs/...` rewrite entries (and the
`api/rs/[...path].rs` entry under `functions`) from `vercel.json`.
The untouched TS functions under `api/**` take over immediately; no
other change is needed. Optionally also remove `api/rs/`,
root `Cargo.toml`/`Cargo.lock`, and `.vercelignore`.
