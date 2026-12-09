# Phase 2b Report — cTrader Trading API (Rust)

Extended the existing Axum crate `rust/crates/jfx_api`; Phase 1/2a intact.
No original TS/Python, `vercel.json`, `package.json`, or `.github/` files were
modified (`git status` shows only `rust/` + `migration/`). No secrets anywhere;
config is env-only, names documented in `rust/crates/jfx_api/.env.example`.

## Endpoint-by-endpoint status

| Endpoint / module | TS source | Rust | Status |
|---|---|---|---|
| `GET /api/ctrader/exchange` | `exchange.ts` | `handlers/ctrader_exchange.rs` | ✅ full parity (405/400/401/503 fail-fast before burning code/502/400 errorCode/503 persist-failed/cookie+`{ok:true}`) |
| `POST /api/ctrader/refresh` | `refresh.ts` | `handlers/ctrader_refresh.rs` | ✅ cached-token path, cookie + DB-grant fallback, lease 503+`Retry-After`, camel/snake tokens, persist-failure 503 |
| `/api/ctrader/accounts` (any method) | `accounts.ts` | `handlers/ctrader_accounts.rs` | ✅ WS probe both hosts (2149) → REST fallback → dedupe; 401/503-missing/502 shapes |
| `/api/ctrader/trade` auth | `trade.ts:457-598` | `handlers/ctrader_trade_auth.rs` | ✅ browser session → PAT (expiry/scope/RPC rate-limit/touch) → raw token; exact messages |
| trade account probe + self-heal | `trade.ts:769-861` | `ctrader_trade.rs`, `ctrader_trade_flow.rs` | ✅ demo/live choice, alt-account heal, `no_live_account_connected`, token re-mint on `ACCESS_TOKEN*` errors, REST listing fallback |
| `check_auth`/`auth_status`, `get_accounts`/`accounts` | `trade.ts:884-911` | `ctrader_trade.rs` | ✅ |
| `get_portfolios`/`portfolios` | `trade.ts:863-882` + locks summaries | `ctrader_trade_actions.rs`, `ctrader_token.rs` | ✅ (`locks:read` gating, `locksRequired`) |
| `account_summary`/`get_trader` (2121) | `trade.ts:924-948` | `ctrader_trade_read.rs` | ✅ cents→units, `account:read` scope gate |
| `stream_spots` (2127) | `trade.ts:950-994` | `ctrader_trade_stream.rs` | ⚠️ real SSE over WS broadcast (ready/spot/keepalive, 10s heartbeat); live event path not exercised (mock emits none) |
| `proxy` (allowlisted payload types) | `trade.ts:999-1037` | `ctrader_trade_read.rs` | ✅ browser-only, credential stripping, forced account id, profile-token injection |
| positions/orders read (2124+2114+spots) | `trade.ts:1042-1162` | `ctrader_trade_read.rs` | ✅ incl. symbol names, 1.4s live-mid snapshot when session supports events, profit estimation |
| `open`/`new_order`/`order`/`buy`/`sell` (2106) | `trade.ts:1167-1374` | `ctrader_trade_open.rs` + `ctrader_trade_open_locks.rs` | ✅ symbol resolve+suggestions, lock gate (403 `locked_by_rule` + context/cooldown + block record), idempotency (400 required / replay `deduplicated` / 409 conflict), agent mark |
| `close_all`, `close` (2111) | `trade.ts:1379-1436` | `ctrader_trade_manage.rs` | ✅ per-position errors collected; volume reconcile fallback 10,000,000 |
| `modify_position` (2110), `modify_order` (2109), `cancel` (2108) | `trade.ts:1441-1517` | `ctrader_trade_manage.rs` | ✅ exact payload rules (present-vs-truthy fields preserved) |
| unknown action / outer errors | `trade.ts:1519-1555` | `ctrader_trade_flow.rs` | ✅ `no_account_on_host` 400, `ctrader_token_invalid` 401+diag, 500 fallback |
| `diag_app` | `trade.ts:393-409` | `ctrader_trade_flow.rs` | ✅ (whitespace flags read raw env, since Config trims) |
| `action=candles|logout` delegation | `trade.ts:416-439` | `ctrader_trade.rs` | ✅ delegates to Phase 2a handlers |
| Trading locks (pure) | `_lib/tradingLocks.ts` | `trading_locks.rs` + `_eval`/`_portfolio` | ✅ 24h cooldown, pending-change elapsed/future rules, whitelist/maxTrades/lotGuard messages, `countOpensToday` (2124+2133), day-key/tz, `toLots` |
| Token service (cache/lease/mint/persist) | `_lib/ctraderSession.ts`, RPC lease, `persistRotatedCtraderToken` | `ctrader_token.rs`, `ctrader_store.rs`, `ctrader_store_persist.rs` | ✅ 60s-skew cache, lease acquire/release-in-finally, legacy `service_config` fallback, upsert→PATCH persist with status/body in errors |
| Broker WS session | `openCtraderSession` (trade.ts + ctraderSession.ts) | `ctrader_ws.rs` (tokio-tungstenite) | ⚠️ implemented (wss JSON, 2100/2102 auth, correlated pending map, ERROR_RES→Err, heartbeat 51, event broadcast, 25s connect bound); **not smoke-tested against a real broker** (safety); mock-verified shapes only. Deviation: 30s per-send timeout added (TS has none) |
| Token HTTP (exchange/refresh/mint) | `fetch` + `AbortSignal.timeout(25000)` | `ctrader_broker.rs` (`ReqwestCtraderBroker`) | ✅ 25s timeouts, GET-code / POST-form-refresh / GET-mint grants |
| Harvester service session | `_lib/ctraderHarvester.ts` | `ctrader_harvester.rs` | ✅ `create_service_session` (service_config rotation load/persist), `list_symbols`, `fetch_trendbars`, period mapping; pure decode/merge/cap already in `harvest.rs` (2a) |
| Harvest cron tick execution | `api/candles/harvest.ts` (not in 2b scope files) | — | ⚠️ still the Phase 2a `harvest_tick` seam: production `ReqwestUpstream::harvest_tick` returns Err; session layer above is ported/tested, tick wiring is not |

## Safety

- Broker behind `CtraderBroker`/`BrokerSession` traits (`ctrader_broker.rs`);
  all route tests inject `MockCtraderBroker` (`mock_broker.rs`) which records
  sends and **cannot** reach a broker. Store behind `Upstream` (mocked in tests).
- Every lock/idempotency rule from `tradingLocks.ts`/`trade.ts` preserved;
  locked or duplicate opens provably send nothing (asserted in tests).
- `#![forbid(unsafe_code)]` in lib+main; scan reports 0 unsafe blocks.

## Tests

- `cargo test --workspace`: **170 passed, 0 failed** (jfx_api lib 35 incl.
  11 ported `tradingLocks.test.ts` cases in `trading_locks_tests.rs`;
  parity 7; routes_a 8; routes_b 5; routes_ctrader 9; routes_trade 7;
  routes_trade_actions 4; doc-tests; ff_calendar/bar_replay suites intact).
- New coverage highlights: duplicate-order prevention (replay + 409 +
  missing-key 400, zero `NEW_ORDER` sends), volume/side validation
  (sell→2, other→1 parity quirk, negative→500 `Invalid volume`),
  auth (browser/PAT scopes+rate-limit/raw-token/missing), lock blocks
  (daily limit + `count_unavailable`), exchange/refresh/accounts gates,
  harvester service session against mocks.
- Self-healing (telemetry iterations 5–7): iter1 9 compile errors → fixed;
  iter2 16/20 (float-id serialization) → `int_or_float`; iter3 all green.
- `cargo clippy --workspace --all-targets -- -D warnings`: **clean**.
- `cargo fmt --all --check`: **clean**. Every `.rs` file ≤400 LOC
  (scan: max code LOC 371, 100% under 400; largest file 394 raw lines).

## Parity

31/31 exact cases (11 ported lock cases + 20 route cases): status codes,
error strings, JSON shapes, headers (`Retry-After`, `Set-Cookie`). No float
tolerance needed — whole-number ids serialize as integers like JS.
**Live-broker A/B parity was not run**: it would place real trades.
Documented deviations: WS per-send 30s timeout (TS: none); `parse_ts_ms`
accepts RFC3339 + a few formats (TS `Date.parse` is broader); invalid-tz
`day_key_in_tz` falls back to UTC (TS: server-local); typed `PortfolioLocks`
serde drops unknown JSONB fields (in-memory only, never written back);
exchange accepts snake_case token fields as a superset of TS camelCase.

## Benchmarks / PGO

Release binary 7.3 MB (fat LTO + `codegen-units=1` already in workspace
profile); 2 s startup probe RSS 7,868 KB. Real PGO **attempted and blocked**:
rustc 1.100 (LLVM 23.1.5) writes profraw v11; every available
`llvm-profdata` (-20/-22) expects v10 and rejected all profiles (verified).
Fallback `-Ctarget-cpu=native` build measured instead (RSS 8,120 KB).
`legacy_baseline`/`soa_simd` stages are N/A for these IO-bound handlers
(Phase 1/2a staircase entries remain in telemetry history).

## Env vars (names only; see `.env.example`)

Existing: `SUPABASE_URL`, `VITE_SUPABASE_URL`, `SUPABASE_ANON_KEY`,
`VITE_SUPABASE_ANON_KEY`, `SUPABASE_SERVICE_ROLE_KEY`, `CTRADER_CLIENT_ID`,
`CTRADER_CLIENT_SECRET`, `HOST`, `PORT`.
Added by 2b: `VITE_CTRADER_CLIENT_ID` (exchange/refresh fallback only),
`CTRADER_ALLOWED_REDIRECT_HOSTS`, `CTRADER_SERVICE_REFRESH_TOKEN`,
`CTRADER_SERVICE_ACCOUNT_ID`, `CTRADER_SERVICE_IS_DEMO`.

## Incomplete / risks (honest list)

1. **No live smoke test** of the WS session or any order path (by design —
   safety). Deploy only behind a proxy after a demo-account staging test;
   correlate failures with broker error strings before touching the grant chain.
2. `harvest_tick` production execution remains a seam (see table).
3. Branch coverage not measured this phase (scan reports 0.0; no llvm-cov run).
4. `stream_spots` + positions live-mid enrichment need a real WS event
   source to exercise; code paths exist but only the mock (no events) ran.
5. Cargo.lock gained `tokio-tungstenite`/`futures-util`/`chrono-tz` (already
   in workspace lock for chrono-tz); MSRV stays 1.74-declared (one
   `is_none_or` was rewritten to `map_or` for clippy MSRV cleanliness).
