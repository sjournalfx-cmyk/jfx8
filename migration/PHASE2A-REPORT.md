# Phase 2a Report — JFX API serverless → Rust (`jfx_api`)

Phase 1 crates (`ff_calendar`, `bar_replay`) were not modified except
`rust/Cargo.toml` gained the `jfx_api` workspace member (and workspace
deps). No TypeScript original was edited or deleted. Nothing under
`api/ctrader/`, `ctraderHarvester.ts`, `ctraderSession.ts`,
`tradingLocks.ts`, React/TS outside `api/`, Python/MT5/vps-manager,
`vercel.json`, `package.json`, `.github/` was touched.

## Endpoint-by-endpoint status

| Endpoint / module | TS source | Status | Notes |
|---|---|---|---|
| `GET /api/candles` | `api/candles/index.ts` | **ported** | param validation, staleness (`2×tf` / 24h), `since` filter, `Cache-Control`, 404/503 shapes |
| `GET\|POST /api/candles/harvest` | `api/candles/harvest.ts` | **partial** | auth (`CRON_SECRET`/`HARVEST_SECRET`, fail-closed), config gate, outcome/note JSON shapes ported. The broker tick (`ctraderHarvester` session, claim loop, 45s budget) is the Phase 2b seam `Upstream::harvest_tick`; the reqwest impl returns an error until 2b lands |
| `GET /api/economic-calendar` | `api/economic-calendar.ts` | **ported** | FF CDN normalize, 15-min in-memory cache, stale fallback, date filter. Preserved TS quirk: empty filter result returns all events (logged as latent bug) |
| `GET /api/finnhub/{route}` | `api/finnhub/[[route]].ts` | **ported** | 9 routes, symbol-required gate, auth + 30/min RL, upstream error mapping (`401/403/429` messages), `{data}` shape |
| `GET /api/fmp/{route}` | `api/fmp/[[route]].ts` | **ported** | 12 routes, symbol-required gate, auth + 30/min RL, error mapping incl `details`, `{data}` shape |
| `POST /api/nvidia` | `api/nvidia.ts` | **ported** | auth (`code: auth_required`), 60/min RL + degraded header, `max_tokens` clamp 4096, 512 KiB → 413, timeout → 504, upstream status/header passthrough (buffered) |
| `POST /api/nvidia` `{zen:true}` | `api/_lib/zenHandler.ts` | **ported** | auth + 60/min RL, free-model remap to NVIDIA, Responses-API model translation (`messages` → `input`) |
| `POST /api/transcribe` | `api/transcribe.ts` | **ported** | auth, 20/min RL, 25 MB → 413, multipart passthrough to OpenAI |
| `GET /api/ctrader/candles` | `api/_lib/candlesHandler.ts` | **partial** | creds gate, session/PAT auth, timeframe/alias/period, count clamp, symbol resolution + suggestions, audit, empty-bars single retry, warnings — all ported. Broker WS (`ctraderSession`) is the Phase 2b seam (`ctrader_symbols`/`ctrader_candles`); reqwest impl errors until 2b. Fixed-in-port: TS retry dereferenced a closed session (documented) |
| `POST /api/ctrader/logout` | `api/_lib/logoutHandler.ts` | **ported** | refresh-cookie expiry (`Max-Age=0; HttpOnly; Secure; SameSite=Lax`), best-effort token-row delete for verified user, `{ok:true}` |
| auth helper | `api/_lib/auth.ts` | **ported** | `require_user`: 401 missing / 500 unconfigured / 401 invalid; `GET /auth/v1/user` via trait |
| rate limit | `api/_lib/rateLimit.ts` | **ported** | RPC `consume_proxy_rate_limit` + degraded local sliding window (max 2000 keys, oldest evicted), `unavailable` only on invalid args |
| API keys | `api/_lib/apiKeys.ts` | **ported** | PAT format, sha256, header extraction, scope implications, order canonicalization/hash, symbol resolve/suggest, `verify_api_key` incl. fallback select, expiry/revocation, RPC 429 vs transport 503, touch + audit fire-and-forget |
| jfxApiKey helpers | `api/_lib/jfxApiKey.ts` | **ported** (pure subset) | `strip_auth_scheme`, `extract_raw_api_key`, `parse_is_demo`, `has_trade_scope`, `to_volume_cents`, `choose_ctrader_account`, `find_alt_account_for_host`, fallback-worthy check, error envelope. `persistRotatedCtraderToken` is Phase 2b (grant chain) — deliberately not ported |
| harvestCore | `api/_lib/harvestCore.js` | **ported** | `decode_trendbars` (10^5 scale), `merge_bars` (incoming wins), `cap_to_newest`, `normalize_symbol` |
| CORS | `api/_lib/cors.ts` | **ported** | origin allowlist (prod + Capacitor + localhost dev), `Vary: Origin`; per-route `*` headers preserved where TS used them |

Out of scope and untouched: everything under `api/ctrader/` (incl.
`exchange/refresh/trade/accounts/callback`), `ctraderHarvester.ts`,
`ctraderSession.ts`, `tradingLocks.ts`, all app code outside `api/`.

## Tests, clippy, parity

- `cargo test --workspace`: **131 passed, 0 failed** (includes Phase 1).
  New `jfx_api` tests: 16 unit (incl. the ported `apiKeys.test.ts` cases:
  PAT format, extraction, scopes, symbol resolution/suggestions, order
  canonicalization), 8 + 5 `oneshot` route tests per endpoint (auth
  required/denied, rate limit 429 + `Retry-After`, bad input 400/404/405/413,
  happy paths with `MockUpstream`, Zen remap, empty-bars retry, logout
  cookie), 7 parity tests, 1 doc-test.
- `cargo clippy --all-targets -- -D warnings`: **clean**.
- `cargo fmt --check`: **clean**. `#![forbid(unsafe_code)]` in `lib.rs`
  and `main.rs`; every `jfx_api` file ≤ 400 LOC (max 361).
- Self-healing: 2 iterations used (limit 5). Iter 1 fixed the PAT
  separator bug, the empty-query `Query<String>` extractor (switched to
  `Uri`), and `HeaderValue` literal handling. Iter 2 fixed clippy/MSRV
  (`is_none_or` → `map_or`), type complexity, and split oversized files.
- Parity: `rust/parity_api.sh` runs 21 TS pure-helper fixtures (node,
  `rust/parity_api_fixture.mjs` re-implements the TS logic inline — the
  originals import Supabase/global fetch and cannot run standalone without
  a TS loader + credentials) against 7 Rust `parity_*` tests on the same
  values. **21/21 match, max abs error 1e-9** (decode rounding).
  - Feasible without network/secrets: PAT format/extraction, scopes,
    order canonicalization + sha256, symbol resolution, trendbar decode,
    `parseIsDemo` truth table, volume conversion, H1 staleness window,
    timeframe alias/period.
  - **Not feasible here** (need live Supabase/upstream credentials):
    `verifyApiKey` end-to-end (PostgREST + RPCs), `requireUser` against a
    real Supabase project, rate-limit RPC, harvest tick, broker candles,
    Finnhub/FMP/NVIDIA/Zen/OpenAI live proxies, FF CDN live fetch.
    These are covered instead by mock-based route tests asserting the
    same status/JSON shapes. This is a real gap: live parity must be run
    once with staging credentials before cutover.

## Environment variables needed

Same names the TS code reads (see `rust/crates/jfx_api/.env.example`,
names only, no values):

`SUPABASE_URL`, `SUPABASE_ANON_KEY`, `SUPABASE_SERVICE_ROLE_KEY`
(+ `VITE_SUPABASE_URL` / `VITE_SUPABASE_ANON_KEY` fallbacks),
`FINNHUB_API_KEY`, `FMP_API_KEY`, `NVIDIA_API_KEY`, `OPENAI_API_KEY`,
`OPENCODE_ZEN_API_KEY`, `CTRADER_CLIENT_ID`, `CTRADER_CLIENT_SECRET`,
`CRON_SECRET`, `HARVEST_SECRET`, `HARVEST_TIMEFRAMES`,
`HARVEST_BATCH_SIZE`, plus `HOST` / `PORT` (defaults `0.0.0.0` / `8080`).

## Run on a Linux VPS behind a reverse proxy

```sh
cd rust
cargo build --release -p jfx_api
# binary: target/release/jfx-api (4.4 MB, fat LTO)
SUPABASE_URL=... SUPABASE_ANON_KEY=... SUPABASE_SERVICE_ROLE_KEY=... \
FINNHUB_API_KEY=... FMP_API_KEY=... NVIDIA_API_KEY=... OPENAI_API_KEY=... \
OPENCODE_ZEN_API_KEY=... CTRADER_CLIENT_ID=... CTRADER_CLIENT_SECRET=... \
CRON_SECRET=... HARVEST_SECRET=... PORT=8080 \
./target/release/jfx-api
```

Put nginx/Caddy in front terminating TLS and proxying `/api/` to
`127.0.0.1:8080`. The `Origin` allowlist, paths, methods, status codes
and JSON shapes match the Vercel deployment, so the web app and Capacitor
shell (which hardcodes `https://www.jfxjournal.site`) keep working once
DNS points there. Run under systemd or a supervisor with a restart
policy; the process fails closed (503) when Supabase env is missing
rather than serving unauthenticated traffic. Do **not** run a second
minter against production during cTrader testing (AGENTS.md §3a) — and
note the broker routes stay inert until Phase 2b anyway.

## Failures / incomplete (honest list)

- **PGO not run.** `llvm-profdata` exists, but no representative workload
  profile was collected in budget; the 4-stage staircase records
  `safe_rust` (binary smoke) and a documented not-run `pgo_lto`. Batch
  parity is fixture-based, not seeded A/B against a live TS runtime.
- **SSE streaming is buffered**, not incrementally flushed: status,
  headers and body bytes are identical, timing is not.
- **Broker seams are Phase 2b**: `ctrader_symbols`/`ctrader_candles`
  (WS trendbars) and `harvest_tick` return errors in the reqwest impl;
  `load_ctrader_connection` returns `None`. HTTP/auth/validation/audit
  around them are ported and tested with mocks.
- **Coverage % not measured** (telemetry records 0.0 for Phase 2a after);
  the 95% target from the skill is not claimed.
- Known TS latent bugs preserved for parity and logged in telemetry:
  unvalidated proxy bodies, calendar filter-returns-all, `verifyApiKey`
  transport→401 collapse, `decodeTrendbars` `Date.now()` fallback.
