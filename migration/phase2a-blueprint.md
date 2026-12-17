# Phase 2a Blueprint — JFX API serverless → Rust (`jfx_api`)

## 1. Scope & method

Port the Phase-2a Vercel serverless functions (auth, rate-limit, API keys,
shared candles, harvest trigger, economic calendar, Finnhub/FMP proxies,
NVIDIA/Zen proxy, transcription proxy, logout) into a new Axum crate
`rust/crates/jfx_api` (binary `jfx-api`) in the existing `rust/` workspace.
Phase 1 crates (`ff_calendar`, `bar_replay`) are untouched except as
workspace members. All TypeScript originals stay unmodified.

Out of scope (Phase 2b / untouched): everything under `api/ctrader/`,
`ctraderHarvester.ts`, `ctraderSession.ts`, `tradingLocks.ts`, all React/TS
outside `api/`, Python/MT5/vps-manager, `vercel.json`, `package.json`, `.github/`.

## 2. Endpoint inventory (source → route)

| TS source | Route(s) | Auth | Notes |
|---|---|---|---|
| `api/_lib/auth.ts` | (helper) | — | `requireUser`: Bearer → Supabase `auth.getUser` |
| `api/_lib/rateLimit.ts` | (helper) | — | RPC `consume_proxy_rate_limit`, local degraded fallback |
| `api/_lib/apiKeys.ts` | (helper) | PAT | `jfx_pat_…` format, scopes, sha256, symbol resolution |
| `api/_lib/jfxApiKey.ts` | (helper) | PAT | header extraction, `parseIsDemo`, volume, account picking (pure helpers ported; `persistRotatedCtraderToken` is Phase 2b) |
| `api/_lib/candlesHandler.ts` | `GET /api/ctrader/candles` (agent live candles) | session or PAT (`trades:read`) | WS trendbars — **partial**: HTTP/auth/validation ported, broker fetch behind `Upstream::ctrader_candles` (Phase 2b seam) |
| `api/_lib/harvestCore.js` | (helper) | — | pure `decodeTrendbars`/`mergeBars`/`capToNewest` ported |
| `api/_lib/zenHandler.ts` | reached via `POST /api/nvidia {zen:true}` | session | Zen/NVIDIA proxy, free-model remap |
| `api/_lib/logoutHandler.ts` | `POST /api/ctrader/logout` | best-effort | clears cookie + deletes token row |
| `api/candles/index.ts` | `GET /api/candles` | public | shared store read, staleness |
| `api/candles/harvest.ts` | `GET\|POST /api/candles/harvest` | `CRON_SECRET`/`HARVEST_SECRET` | overlap guard, claim loop — **partial**: loop behind `Upstream::harvest_tick` seam (ctraderHarvester is 2b) |
| `api/economic-calendar.ts` | `GET /api/economic-calendar` | public | FF CDN + 15-min in-memory cache |
| `api/finnhub/[[route]].ts` | `GET /api/finnhub/{route}` | session + RL 30/min | 9 routes |
| `api/fmp/[[route]].ts` | `GET /api/fmp/{route}` | session + RL 30/min | 12 routes |
| `api/nvidia.ts` | `POST /api/nvidia` (+ `{zen:true}`) | session + RL 60/min | clamp `max_tokens`, 512 KiB cap |
| `api/transcribe.ts` | `POST /api/transcribe` | session + RL 20/min | 25 MB cap, multipart passthrough |

## 3. Architecture

- `config.rs` — env-only `Config` (same names as TS `process.env.X` calls sites read; all `.trim()`ed, trailing `/` stripped from `SUPABASE_URL`). No secrets in code; `.env.example` lists names only.
- `upstream.rs` — `Upstream` trait (async) abstracting **every** network call: Supabase auth/RL/REST, FF CDN, Finnhub, FMP, NVIDIA, Zen, OpenAI transcribe, cTrader-token-load/candles/harvest seams, logout delete. `ReqwestUpstream` implements it with one `reqwest::Client`; tests use `MockUpstream` (no real network).
- `auth.rs` — `require_user` (401 missing / 500 unconfigured / 401 invalid), `has_auth_header`.
- `ratelimit.rs` — `rate_limit(key, limit, window_ms)` with degraded local sliding window (max 2000 keys, oldest evicted) mirroring `rateLimit.ts`.
- `apikeys.rs` — PAT regex-equivalent check (no regex crate needed for the fixed shape, but workspace regex is available — hand-rolled char checks to avoid a dep), `hash_api_key` (sha256), `extract_raw_key`, `check_scopes` (`*:write` ⇒ matching `*:read`), `canonical_order_params`/`hash_order_params`, `resolve_symbol_id`, `suggest_symbols`, `verify_api_key` (format → lookup w/ fallback select → expiry → revocation → scope → RPC rate-limit → fire-and-forget touch/audit), `audit_api_key_call`.
- `jfxkey.rs` — `strip_auth_scheme`, `extract_raw_api_key`, `is_jfx_api_key`, `parse_is_demo`, `has_trade_scope`, `to_volume_cents`, `choose_ctrader_account`, `find_alt_account_for_host`, `is_fallback_worthy_ctrader_error`, `api_key_error`.
- `harvest.rs` — pure `decode_trendbars`, `merge_bars`, `cap_to_newest`, `normalize_symbol`.
- `cors.rs` — allowlist (prod + Capacitor + localhost dev), `Vary: Origin`.
- `handlers/*.rs` — one file per route family: `candles.rs` (shared store + harvest trigger), `calendar.rs`, `finnhub.rs`, `fmp.rs`, `nvidia.rs` (incl. Zen branch), `transcribe.rs`, `agent_candles.rs` (candlesHandler), `logout.rs`.
- `error.rs` — small typed `ApiError` → `(StatusCode, Json)` mapping helpers keeping TS JSON shapes byte-compatible (`{error}`, `{error,code}`, `{data}`, `{error,status,…}`).
- `main.rs` — reads `Config::from_env()`, binds `HOST`/`PORT` (defaults `0.0.0.0:8080`, overridden by `PORT`), serves `app()`; `lib.rs` exposes `app(upstream, config) -> Router` for `tower::ServiceExt::oneshot` tests.

Dependencies (already in workspace where possible): `axum 0.8`, `tokio 1` (rt-multi-thread, macros, time, sync), `reqwest 0.12` (json, rustls-tls), `serde`, `serde_json` (preserve_order), `sha2 0.10`, `chrono` (workspace), `tower 0.5` (dev, util). `thiserror` workspace. All safe Rust; `#![forbid(unsafe_code)]` in `lib.rs` and `main.rs`.

Parity notes per endpoint are in `PHASE2A-REPORT.md`; `rust/parity_api.sh` compares TS vs Rust on fixture requests where feasible without network/secrets (pure helpers + handler logic against mocks), and reports per-endpoint feasibility.

## 4. Latent bugs found (preserved or documented, never silently fixed)

1. Proxy bodies are never schema-validated (nvidia/transcribe/finnhub/fmp) — Rust mirrors: forwards JSON, clamps only `max_tokens`, enforces size caps from headers.
2. `candlesHandler.ts` empty-bars retry calls `session.send` after `session.close()` + `session = null` — Rust keeps one bounded retry through the trait (which reopens server-side) and flags the original as buggy.
3. `economic-calendar.ts` returns **all** events when the date filter matches nothing — preserved, logged as latent bug.
4. `verifyApiKey` collapses Supabase transport errors into `401 invalid_api_key` — preserved (documented); RPC transport failure stays `503 rate_limiter_unavailable` as in TS.
5. `mergeBars`/`decodeTrendbars` fall back to `Date.now()` for missing timestamps — Rust uses system time only in that branch (untestable deterministically; documented).

## 5. Testing

- Port of `apiKeys.test.ts` (pattern, extraction, scopes, symbol resolution, suggestions, order canonicalization) in `apikeys` unit tests.
- `oneshot` route tests per endpoint: auth required/denied, rate limit (429 + `Retry-After`), bad input (400/404/405/413), happy path with `MockUpstream`.
- Pure-logic parity: `jfxkey` / `harvest` unit tests; A/B parity script `rust/parity_api.sh` for the pure helpers and handler fixtures where feasible without network/secrets.
- `cargo test --workspace`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.

## 6. Risks / deferred

- cTrader WS trendbars (`candlesHandler` broker fetch) and the harvest loop's `ctraderHarvester` session are Phase 2b seams behind the trait; HTTP/auth/validation/audit are ported now.
- SSE streaming bodies are buffered in Rust (non-stream upstream text passthrough) — shape/status/headers preserved, incremental flush is not.
- Supabase JS SDK `auth.getUser` maps to `GET /auth/v1/user` with the anon key; RPC table shapes map to PostgREST calls. Both go through the trait so tests never touch the network.
